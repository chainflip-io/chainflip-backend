#!/bin/bash
binary=./target/${1:-release}/chainflip-node
steps=20
repetitions=10
min_duration=10

while [ $# -gt 0 ]; do
    if [[ $1 == "--"* ]]; then
        v="${1/--/}"
        declare "$v"="$2"
        shift
    fi
    shift
done

# Binary location
BINARY=$binary
# Number of steps across component ranges
STEPS=$steps
# Number of times we repeat a benchmark
REPEAT=$repetitions
# Minimum time in seconds to keep sampling each benchmark. The analysis needs memory quadratic in the
# number of samples, so very fast benchmarks can run out of memory if this is too high. With 0, there
# can be too few samples to fit storage items that are only accessed for some component values.
MIN_DURATION=$min_duration

echo "Benchmarking $BINARY with $STEPS steps, $REPEAT repetitions and a minimum duration of ${MIN_DURATION}s"

# Template file by which we generate the weight files
TEMPLATE=state-chain/chainflip-weight-template.hbs
echo "Executing benchmarks..."

pallets=$(ls state-chain/pallets | grep -v .md)

# Use dev-3 to run the benchmarks (required by Broadcast pallet)
for pallet in $pallets ; do
  echo "Running benchmark for: $pallet"
  pallet_fmt="pallet_$(echo $pallet|tr "-" "_")"
  $BINARY benchmark pallet \
    --pallet "$pallet_fmt" \
    --extrinsic '*' \
    --output "state-chain/pallets/$pallet/src/weights.rs" \
    --steps="$STEPS" \
    --repeat="$REPEAT" \
    --min-duration="$MIN_DURATION" \
    --template="$TEMPLATE" \
    --chain=dev-3

    if [ $? -eq 0 ]
    then
        echo "Benchmark for $pallet_fmt was successful!"
    else
        echo "Benchmark for $pallet_fmt failed!"
        exit 1
    fi
done

echo "Benchmarking for all pallets was successful!"