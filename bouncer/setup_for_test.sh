#!/bin/bash
set -e
source ./resolve_node_count.sh "$1"

# Every localnet starts with bashful as its only authority. The other nodes have to be bidding
# before setup_vaults forces its rotation, so that the rotation brings them into the authority set.
if [[ "$NODE_COUNT" == "3" ]]; then
  ./commands/join_node.ts doc dopey
fi

./commands/setup_vaults.ts
./commands/setup_concurrent.ts

echo "✅ Ready for test to run"
