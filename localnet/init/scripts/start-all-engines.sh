#!/bin/bash

# Starts all the engines necessary for the network, or for an upgrade.

# These need to match what's in the manage.py script.
SC_RPC_PORT=9944
HEALTH_PORT=5555
# if INIT_RUN is not set then set it to true
INIT_RUN=${INIT_RUN:-true}
ENGINE_P2P_PORT=3100
LOG_PORT=30687
for NODE in $SELECTED_NODES; do
    # Only the genesis authority has a keyshare for the genesis keys. The other engines start
    # with an empty db and get their keyshares from the keygen of the rotation they join in.
    GENESIS_KEYSHARE_DB="$LOCALNET_INIT_DIR/keyshare/1-node/$NODE.db"
    mkdir -p "/tmp/chainflip/$NODE"
    if $INIT_RUN && [[ -e "$GENESIS_KEYSHARE_DB" ]]; then
        echo "Copying db to tmp for $NODE"
        cp -R "$GENESIS_KEYSHARE_DB" "/tmp/chainflip/$NODE"
    else
        echo "Not copying db to tmp for $NODE"
    fi
    BINARY_ROOT_PATH=$BINARY_ROOT_PATH NODE_NAME=$NODE P2P_PORT=$ENGINE_P2P_PORT SC_RPC_PORT=$SC_RPC_PORT LOG_PORT=$LOG_PORT HEALTH_PORT=$HEALTH_PORT LOG_SUFFIX=$LOG_SUFFIX $LOCALNET_INIT_DIR/scripts/start-engine.sh
    echo "🚗 Starting chainflip-engine of $NODE ..."
    ((SC_RPC_PORT++))
    ((ENGINE_P2P_PORT++))
    ((HEALTH_PORT++))
    ((LOG_PORT++))
done