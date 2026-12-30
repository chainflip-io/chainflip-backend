export LOCALNET_INIT_DIR=localnet/init
export WORKFLOW=build-localnet
export LOCALNET_NODES=("bashful" "doc" "dopey")
# The only genesis authority. The other nodes join through the rotation that the bouncer's
# `setup_vaults` forces, so every node count runs on the 1-node external-chain images.
export GENESIS_NODE="${LOCALNET_NODES[0]}"
export INIT_RPC_PORT=9944
export REQUIRED_BINARIES="engine-runner chainflip-node chainflip-broker-api chainflip-lp-api"
# The native (non-docker) processes that `destroy` is allowed to kill.
export LOCALNET_BINARIES="$REQUIRED_BINARIES solana-test-validator"
export INIT_CONTAINERS="eth-init solana-init"
export CORE_CONTAINERS="bitcoin geth bsc polkadot1 polkadot2 assethub redis tron tron-peer"
export DEPOSIT_MONITOR_CONTAINER="deposit-monitor"
export ARB_CONTAINERS="sequencer staker-unsafe poster"
export SOLANA_BASE_PATH="/tmp/solana"
export CHAINFLIP_BASE_PATH="/tmp/chainflip"
export DEBUG_OUTPUT_DESTINATION=${DEBUG_OUTPUT_DESTINATION:-"$CHAINFLIP_BASE_PATH/debug.log"}
export BACKSPIN=${BACKSPIN:-"false"}
export LOCALNET_SPEED_SETTING=${LOCALNET_SPEED_SETTING:-"default"}

source ./localnet/helper.sh

mkdir -p $CHAINFLIP_BASE_PATH
mkdir -p $SOLANA_BASE_PATH
touch $CHAINFLIP_BASE_PATH/debug.log

set -eo pipefail

if [[ $CI == true ]]; then
  set -x
  additional_docker_compose_up_args="--quiet-pull"
  additional_docker_compose_down_args="--volumes --remove-orphans"
  if [[ -z "$NODE_COUNT" ]]; then
    export NODE_COUNT="1"
  fi
else
  additional_docker_compose_up_args=""
  additional_docker_compose_down_args="--volumes --remove-orphans"
fi

echo "👋 Welcome to Chainflip localnet"
echo "🔧 Setting up..."
echo "🕵🏻‍♂️  For full debug log, check $DEBUG_OUTPUT_DESTINATION"

command_exists() {
    command -v "$1" >>$DEBUG_OUTPUT_DESTINATION 2>&1
}

if command_exists docker-compose; then
    DOCKER_COMPOSE_CMD="docker-compose"
elif command_exists docker && docker --version >>$DEBUG_OUTPUT_DESTINATION 2>&1; then
    if docker compose version >/dev/null 2>&1; then
        DOCKER_COMPOSE_CMD="docker compose"
    else
        echo "Error: Docker is available but 'docker compose' command is not supported." >>$DEBUG_OUTPUT_DESTINATION 2>&1
        exit 1
    fi
else
    echo "Error: Neither docker-compose nor docker compose commands are available." >>$DEBUG_OUTPUT_DESTINATION 2>&1
    exit 1
fi

function select_nodes(){
  # NODE_COUNT is a plain number. The "-node" suffix is still accepted because the upgrade test
  # shares one NODE_COUNT between these scripts and the previous release's, which require it.
  export NODE_COUNT=${NODE_COUNT%-node}
  if [[ $NODE_COUNT == "1" ]]; then
    export SELECTED_NODES="$GENESIS_NODE"
  elif [[ $NODE_COUNT == "3" ]]; then
    export SELECTED_NODES="${LOCALNET_NODES[*]}"
  else
    echo "❌ Invalid node count ($NODE_COUNT)"
    exit 1
  fi
}

# The compose project name, container names, host ports and base paths are all fixed, and
# `destroy` kills the localnet binaries machine-wide, so a second localnet would corrupt the first.
function ensure_no_running_localnet() {
  local reasons=()
  mkdir -p $CHAINFLIP_BASE_PATH

  if [[ -n "$($DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" ps -a -q 2>/dev/null)" ]]; then
    reasons+=("the 'chainflip-localnet' docker compose project has containers")
  fi
  if [[ -n "$(pids_by_binary_name $LOCALNET_BINARIES)" ]]; then
    reasons+=("localnet processes are running ($LOCALNET_BINARIES)")
  fi
  if (exec 3<>"/dev/tcp/127.0.0.1/$INIT_RPC_PORT") 2>/dev/null; then
    reasons+=("port $INIT_RPC_PORT is in use")
  fi

  if [[ ${#reasons[@]} -eq 0 ]]; then
    return 0
  fi

  echo "❌ Another localnet is already running:"
  printf '   • %s\n' "${reasons[@]}"
  local started_from
  started_from=$(source $CHAINFLIP_BASE_PATH/settings.sh 2>/dev/null && echo "$LOCALNET_ROOT") || true
  if [[ -n "$started_from" && "$started_from" != "$(pwd)" ]]; then
    echo "   It was started from another checkout: $started_from"
  fi
  echo "   Destroy it with './localnet/manage.sh' (destroy), or replace it with './localnet/recreate.sh'."
  exit 1
}

# Prints a progress message, prefixed with the time since the build started.
function step() {
  local elapsed=$((SECONDS - ${BUILD_STARTED_AT:-$SECONDS}))
  printf '[%d:%02d] %s\n' $((elapsed / 60)) $((elapsed % 60)) "$*"
}

# Runs a start-up step concurrently with whatever follows. `wait_for_background_steps` joins them.
BACKGROUND_PIDS=()
BACKGROUND_NAMES=()
function run_in_background() {
  "$@" &
  BACKGROUND_PIDS+=($!)
  BACKGROUND_NAMES+=("$1")
}

# Children are listed before their parent is killed: once it dies they are re-parented to init and
# `pgrep -P` no longer finds them. Killing the parent first also stops it from starting new ones.
function kill_process_tree() {
  local children child
  children=$(pgrep -P "$1" || true)
  kill "$1" 2>/dev/null || true
  for child in $children; do kill_process_tree "$child"; done
}

# Steps that are still running when the build exits early would otherwise be orphaned.
function kill_background_steps() {
  local pid
  for pid in "${BACKGROUND_PIDS[@]}"; do kill_process_tree "$pid"; done
}
trap kill_background_steps EXIT

# Waits for every step before reporting, so that a failure doesn't orphan the others.
function wait_for_background_steps() {
  local i failed=()
  for i in "${!BACKGROUND_PIDS[@]}"; do
    wait "${BACKGROUND_PIDS[$i]}" || failed+=("${BACKGROUND_NAMES[$i]}")
  done
  BACKGROUND_PIDS=()
  BACKGROUND_NAMES=()
  if ((${#failed[@]})); then
    echo "❌ Start-up step(s) failed: ${failed[*]}. Check $DEBUG_OUTPUT_DESTINATION"
    exit 1
  fi
}

function start_deposit_monitor() {
  step "🔬 Starting Deposit Monitor ..."
  LOCALNET_INIT_DIR=$LOCALNET_INIT_DIR \
  DOCKER_COMPOSE_CMD=$DOCKER_COMPOSE_CMD \
  DEPOSIT_MONITOR_CONTAINER=$DEPOSIT_MONITOR_CONTAINER \
  additional_docker_compose_up_args=$additional_docker_compose_up_args \
  ./$LOCALNET_INIT_DIR/scripts/start-deposit-monitor.sh
  step "🔬 Deposit Monitor started"
}

function start_indexer() {
  step "🗂️ Starting Indexer ..."
  $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" up postgres indexer $additional_docker_compose_up_args -d >>$DEBUG_OUTPUT_DESTINATION 2>&1
  create_webstack_databases
  step "🗂️ Indexer started"
}

function generate_bouncer_types() {
  step "📐 Updating event schemas ..."
  (cd bouncer && ./commands/generate_event_schemas.ts) >>$DEBUG_OUTPUT_DESTINATION 2>&1
  step "📐 Updating chaintypes ..."
  (cd bouncer && ./commands/generate_chaintypes.ts) >>$DEBUG_OUTPUT_DESTINATION 2>&1
  step "📐 Bouncer types updated"
}

build-localnet() {
  BUILD_STARTED_AT=$SECONDS
  select_nodes
  ensure_no_running_localnet

  if ! which solana-test-validator >>$DEBUG_OUTPUT_DESTINATION 2>&1; then
    echo "❌  Solana is not installed, please see https://solana.com/developers/guides/getstarted/setup-local-development#3-install-the-solana-cli"
    exit 1
  fi

  if [[ ! -d $BINARY_ROOT_PATH ]]; then
    echo "❌  Couldn't find directory at $BINARY_ROOT_PATH"
    exit 1
  fi
  for binary in $REQUIRED_BINARIES; do
    if [[ ! -f $BINARY_ROOT_PATH/$binary ]]; then
      echo "❌ Couldn't find $binary at $BINARY_ROOT_PATH"
      exit 1
    fi
  done

  mkdir -p $CHAINFLIP_BASE_PATH
  save_settings
  touch $DEBUG_OUTPUT_DESTINATION

  if [[ "$LOCALNET_SPEED_SETTING" == "turbo" ]]; then
    echo "🏎️ Turbo mode enabled. If available, turbo docker images will be used for external chains."
  else
    echo "🚶 Default speed. Default docker images will be used for external chains."
  fi

  step "🪢 Pulling Docker Images"
  $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" pull --quiet >>$DEBUG_OUTPUT_DESTINATION 2>&1
  step "🔮 Initializing Network"
  $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" up $INIT_CONTAINERS $additional_docker_compose_up_args >>$DEBUG_OUTPUT_DESTINATION 2>&1

  tar -xzf $SOLANA_BASE_PATH/solana-ledger.tar.gz -C $SOLANA_BASE_PATH
  rm -rf $SOLANA_BASE_PATH/solana-ledger.tar.gz

  # Solana only needs the ledger extracted above, so it starts up alongside the containers.
  ./localnet/init/scripts/start-solana.sh

  step "🏗 Building network"
  $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" up $CORE_CONTAINERS $additional_docker_compose_up_args -d >>$DEBUG_OUTPUT_DESTINATION 2>&1

  step "🪙 Waiting for Bitcoin node to start"
  check_endpoint_health -s --user flip:flip -H 'Content-Type: text/plain;' --data '{"jsonrpc":"1.0", "id": "1", "method": "getblockchaininfo", "params" : []}' http://localhost:8332 >>$DEBUG_OUTPUT_DESTINATION

  step "💎 Waiting for ETH node to start"
  check_endpoint_health -s -H "Content-Type: application/json" --data '{"jsonrpc":"2.0","method":"net_version","params":[],"id":67}' http://localhost:8545 >>$DEBUG_OUTPUT_DESTINATION
  wscat -c ws://127.0.0.1:8546 -x '{"jsonrpc":"2.0","method":"net_version","params":[],"id":67}' >>$DEBUG_OUTPUT_DESTINATION

  # Arbitrum only depends on the ETH node, so it starts up alongside the remaining chains.
  step "🦑 Starting Arbitrum nodes"
  $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" up $ARB_CONTAINERS $additional_docker_compose_up_args -d >>$DEBUG_OUTPUT_DESTINATION 2>&1
  step "🪄 Deploying L2 Contracts"
  $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" up arb-init $additional_docker_compose_up_args -d >>$DEBUG_OUTPUT_DESTINATION 2>&1

  step "🌞 Waiting for TRON node to start"
  check_endpoint_health -s -X POST -H "Content-Type: application/json" http://localhost:8090/wallet/getnowblock >>$DEBUG_OUTPUT_DESTINATION
  step "🌞 Waiting for TRON peer to connect"
  ./localnet/init/scripts/wait-for-tron-peer.sh

  step "🔶 Waiting for BSC node to start"
  check_endpoint_health -s -H "Content-Type: application/json" --data '{"jsonrpc":"2.0","method":"net_version","params":[],"id":67}' http://localhost:8645 >>$DEBUG_OUTPUT_DESTINATION
  wscat -c ws://127.0.0.1:8645 -x '{"jsonrpc":"2.0","method":"net_version","params":[],"id":67}' >>$DEBUG_OUTPUT_DESTINATION

  step "🚦 Waiting for polkadot nodes to start"
  REPLY=$(check_endpoint_health -H "Content-Type: application/json" -s -d '{"id":1, "jsonrpc":"2.0", "method": "chain_getBlockHash", "params":[0]}' 'http://localhost:9947') || [ -z $(echo $REPLY | grep -o '\"result\":\"0x[^"]*' | grep -o '0x.*') ]
  DOT_GENESIS_HASH=$(echo $REPLY | grep -o '\"result\":\"0x[^"]*' | grep -o '0x.*')

  step "☀️ Waiting for Solana node to start"
  check_endpoint_health -s http://localhost:8899 >> $DEBUG_OUTPUT_DESTINATION 2>&1

  # This is unset on `destroy()`
  export DOT_GENESIS_HASH=${DOT_GENESIS_HASH:2}

  KEYS_DIR=./$LOCALNET_INIT_DIR/keys
  CHAINSPEC_DIR=./state-chain/node/chainspecs

  if [ $BACKSPIN == "true" ]; then
      if [ $NODE_COUNT != "1" ]; then
          echo "Error: Backspin chainspec is only supported for 1 node"
          exit 1
      fi
      export CHAIN="$CHAINSPEC_DIR/backspin.chainspec.raw.json"
  else
      export CHAIN="dev"
  fi
  step "Starting $NODE_COUNT node(s) with chainspec: $CHAIN"

  BINARY_ROOT_PATH=$BINARY_ROOT_PATH \
  SELECTED_NODES=$SELECTED_NODES \
  NODE_COUNT=$NODE_COUNT \
  INIT_RPC_PORT=$INIT_RPC_PORT \
  LOCALNET_INIT_DIR=$LOCALNET_INIT_DIR \
  KEYS_DIR=$KEYS_DIR \
  CHAINSPEC_DIR=$CHAINSPEC_DIR \
  CHAIN=$CHAIN \
  ./$LOCALNET_INIT_DIR/scripts/start-all-nodes.sh

  step "🚧 Checking health ..."

  RPC_PORT=$INIT_RPC_PORT
  for NODE in $SELECTED_NODES; do
      check_endpoint_health -s -H "Content-Type: application/json" -d '{"id":1, "jsonrpc":"2.0", "method": "chain_getBlock"}' "http://localhost:$RPC_PORT" >>$DEBUG_OUTPUT_DESTINATION
      step "💚 $NODE's chainflip-node is running!"
      ((RPC_PORT++))
  done

  # Get and print CF block time (the rpc returns a scale encoded value)
  SLOT_DURATION="$(curl --silent --location 'http://localhost:9944' \
    --header 'Content-Type: application/json' \
    --data '{"id":9,"jsonrpc":"2.0","method":"state_call","params":["AuraApi_slot_duration",""]}' | jq -r '.result')"
  if [[ $SLOT_DURATION == 0x7017000000000000 ]]; then
    step "🕐 Block time is 6000ms."
  elif [[ $SLOT_DURATION == 0xe803000000000000 ]]; then
    step "🕐 Block time is 1000ms."
  else
    step "🕐 Warning: unrecognized block time: ${SLOT_DURATION} ⚠️"
  fi

  NODE_COUNT=$NODE_COUNT \
  BINARY_ROOT_PATH=$BINARY_ROOT_PATH \
  SC_RPC_PORT=$INIT_RPC_PORT \
  LOCALNET_INIT_DIR=$LOCALNET_INIT_DIR \
  SELECTED_NODES=$SELECTED_NODES \
  ./$LOCALNET_INIT_DIR/scripts/start-all-engines.sh

  step "🕺 Starting Broker API ..."
  KEYS_DIR=$KEYS_DIR ./$LOCALNET_INIT_DIR/scripts/start-broker-api.sh $BINARY_ROOT_PATH

  step "🤑 Starting LP API ..."
  KEYS_DIR=$KEYS_DIR ./$LOCALNET_INIT_DIR/scripts/start-lp-api.sh $BINARY_ROOT_PATH

  # These only need the State Chain node, so they don't wait for the engines or for each other.
  run_in_background start_deposit_monitor
  run_in_background start_indexer
  run_in_background generate_bouncer_types

  step "Starting engines health check ..."

  # Only the genesis node's engine is checked: the other engines serve their health endpoint
  # once their account has the Validator role, which they get when they join (see
  # bouncer/commands/join_node.ts).
  while true; do
      output=$(check_endpoint_health "http://localhost:5555/health")
      echo "🩺 Checking $GENESIS_NODE's chainflip-engine health ..."
      if [[ $output == "RUNNING" ]]; then
          step "💚 $GENESIS_NODE's chainflip-engine is running!"
          break
      fi
      sleep 1
  done
  if [[ "$SELECTED_NODES" != "$GENESIS_NODE" ]]; then
      step "⏳ ${SELECTED_NODES#"$GENESIS_NODE" } are not validators yet. They join when the bouncer's setup_for_test.sh runs."
  fi

  wait_for_background_steps
  step "🏁 Build finished"

  print_success
}

destroy() {
  echo "💣 Destroying network..."
  $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" down $additional_docker_compose_down_args >>$DEBUG_OUTPUT_DESTINATION 2>&1
  kill_by_binary_name $LOCALNET_BINARIES
  rm -rf "/tmp/chainflip"
  rm -rf $SOLANA_BASE_PATH

  unset DOT_GENESIS_HASH

  echo "✅ Done"
}

yeet() {
    destroy
    read -p "🚨💣 WARNING 💣🚨 Do you want to delete all Docker images and containers on your machine? [yesPleaseYeetAll/N] " YEET
    YEET=${YEET:-"N"}
    if [[ $YEET == "yesPleaseYeetAll" ]]; then
      echo "🚨💣🚨💣 Yeeting all docker containers and images 🚨💣🚨💣"
      # Stop all running Docker containers
      if [[ "$(docker ps -q -a)" ]]; then
          docker stop $(docker ps -a -q)
      else
          echo "No Docker containers found, skipping..."
      fi

      # Remove all Docker containers
      if [[ "$(docker ps -q -a)" ]]; then
          docker rm $(docker ps -a -q)
      else
          echo "No Docker containers found, skipping..."
      fi

      # Remove all Docker images
      if [[ "$(docker images -q -a)" ]]; then
          docker rmi $(docker images -a -q)
      else
          echo "No Docker images found, skipping..."
      fi

      # Remove all Docker networks
      if [[ "$(docker network ls -q)" ]]; then
          docker network prune -f
      else
          echo "No Docker networks found, skipping..."
      fi

      # Remove all Docker volumes
      if [[ "$(docker volume ls -q)" ]]; then
          docker volume prune -f
      else
          echo "No Docker volumes found, skipping..."
      fi
  fi
}

logs() {
  echo "🤖 Which service would you like to tail?"
  select SERVICE in node engine broker lp polkadot1 polkadot2 assethub geth bitcoin solana poster sequencer staker debug redis tron all deposit-monitor; do
    if [[ $SERVICE == "all" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow
      tail -f $CHAINFLIP_BASE_PATH/*/chainflip-*.log
    fi
    if [[ $SERVICE == "polkadot1" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow polkadot1
    fi
    if [[ $SERVICE == "polkadot2" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow polkadot2
    fi
    if [[ $SERVICE == "assethub" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow assethub
    fi
    if [[ $SERVICE == "geth" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow geth
    fi
    if [[ $SERVICE == "bitcoin" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow bitcoin
    fi
    if [[ $SERVICE == "poster" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow poster
    fi
    if [[ $SERVICE == "redis" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow redis
    fi
    if [[ $SERVICE == "sequencer" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow sequencer
    fi
    if [[ $SERVICE == "staker" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow staker-unsafe
    fi
    if [[ $SERVICE == "tron" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow tron
    fi
    if [[ $SERVICE == "deposit-monitor" ]]; then
      $DOCKER_COMPOSE_CMD -f localnet/docker-compose.yml -p "chainflip-localnet" logs --follow deposit-monitor
    fi
    if [[ $SERVICE == "node" ]] || [[ $SERVICE == "engine" ]]; then
      select NODE in bashful doc dopey; do
        tail -f $CHAINFLIP_BASE_PATH/$NODE/chainflip-$SERVICE.*log
      done
    fi
    if [[ $SERVICE == "broker" ]]; then
      tail -f $CHAINFLIP_BASE_PATH/chainflip-broker-api.*log
    fi
    if [[ $SERVICE == "lp" ]]; then
      tail -f $CHAINFLIP_BASE_PATH/chainflip-lp-api.*log
    fi
    if [[ $SERVICE == "solana" ]]; then
      tail -f $SOLANA_BASE_PATH/solana.*log
    fi
    if [[ $SERVICE == "debug" ]]; then
      cat $CHAINFLIP_BASE_PATH/debug.log
    fi
    break
  done
}

bouncer() {
  (
    cd ./bouncer
    echo "🔧 Setting up Bouncer"
    echo "💾 Installing packages ..."
    pnpm install >>$DEBUG_OUTPUT_DESTINATION 2>&1
    ./fast_bouncer.sh
  )
}

function save_settings() {
cat <<EOF > $CHAINFLIP_BASE_PATH/settings.sh
export NODE_COUNT=${NODE_COUNT}
export BINARY_ROOT_PATH=${BINARY_ROOT_PATH}
export LOCALNET_ROOT=$(pwd)
EOF
}

function load_settings(){
  if [ -f $CHAINFLIP_BASE_PATH/settings.sh ]; then
    source $CHAINFLIP_BASE_PATH/settings.sh
    echo "📦 Loaded settings from $CHAINFLIP_BASE_PATH/settings.sh"
  fi
}
