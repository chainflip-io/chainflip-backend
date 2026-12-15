#!/bin/bash
set -e
source ./resolve_node_count.sh "$1"
./commands/observe_block.ts 5
./setup_for_test.sh $NODE_COUNT
./test_commands/all_cuncurrent_tests.sh $NODE_COUNT
