#!/bin/bash
set -e
source ./resolve_node_count.sh "$1"

# setup_vaults reads NODE_COUNT: it joins the nodes that aren't genesis authorities before it
# forces its rotation.
./commands/setup_vaults.ts
./commands/setup_concurrent.ts

echo "✅ Ready for test to run"
