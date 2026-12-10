# Sourced, not executed. Exports NODE_COUNT (1 or 3) from, in order: the first argument, the
# environment, and the settings saved by the running localnet. A "-node" suffix is dropped.
NODE_COUNT=${1:-$NODE_COUNT}
LOCALNET_SETTINGS=/tmp/chainflip/settings.sh
if [[ -z "$NODE_COUNT" && -f $LOCALNET_SETTINGS ]]; then
  NODE_COUNT=$(source $LOCALNET_SETTINGS && echo "$NODE_COUNT")
fi
NODE_COUNT=${NODE_COUNT%-node}
export NODE_COUNT=${NODE_COUNT:-1}
