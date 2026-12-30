#!/bin/bash
set -e
echo "Running full bouncer 🧪"
source ./resolve_node_count.sh "$1"
./setup_for_test.sh $NODE_COUNT
NODE_COUNT=$NODE_COUNT LOCALNET=$LOCALNET pnpm vitest --maxConcurrency=100 run -t "GasLimitCcmSwaps"
NODE_COUNT=$NODE_COUNT LOCALNET=$LOCALNET pnpm vitest --maxConcurrency=100 run -t "ConcurrentTests"
NODE_COUNT=$NODE_COUNT LOCALNET=$LOCALNET pnpm vitest run -t "SerialTests2"