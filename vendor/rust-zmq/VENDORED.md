# Vendored `zmq`, `zmq-sys` and `zeromq-src`

This directory is the engine's ZeroMQ binding and the libzmq source it builds. It is a path
dependency of the workspace (`zmq` in the root `Cargo.toml`) and is excluded from the workspace
members, so workspace-wide `fmt`, `clippy` and `test` do not cover it.

## Provenance

| Part | Source |
| --- | --- |
| `zmq`, `zmq-sys`, `zeromq-src` build glue | `chainflip-io/rust-zmq`, tag `chainflip-v0.9.2+2` (commit `cada1fc77fbccf5acd4646e16df135aa633f5dea`) |
| `zeromq-src/vendor` | libzmq 4.3.4 release tarball `zeromq-4.3.4.tar.gz` from the `zeromq/libzmq` GitHub release `v4.3.4` |

Tarball checksums, verified against the release's `SHA1SUMS`:

- SHA-1: `47277a64749049123d1401600e8cfbab10a3ae28`
- SHA-256: `c593001a89f5a85dd2ddf564805deb860e02471171b3f204944857336295c3e5`

## Local modifications

Relative to the tag above:

- `zeromq-src/vendor` replaced with the libzmq 4.3.4 tarball contents (was 4.3.2).
- `zeromq-src/Cargo.toml`: version metadata updated to `0.1.10+4.3.4`.
- `zmq-sys/Cargo.toml`: comment on the `zeromq-src` dependency.
- The fork's AppVeyor and Travis configuration is not included.
- `rustfmt.toml` added so that the workspace's `cargo fmt --all` leaves this directory alone.
- `zmq-sys/build/vendored.rs`: `zeromq-src/vendor` is declared as a build input, so that a change
  to the libzmq source rebuilds it.

Local fixes relative to the libzmq 4.3.4 tarball:

- `src/stream_engine_base.cpp`: the heartbeat interval timer is cancelled once the engine has
  recorded an I/O error with input stopped.
- `src/zmtp_engine.cpp`: no PONG is produced in that state. A PING without the TTL that ZMTP 3.1
  requires is ignored; the `engine-p2p` test `zmtp_ping` covers it. This is the check proposed
  in [zeromq/libzmq#4944](https://github.com/zeromq/libzmq/pull/4944), which no upstream release
  includes yet.
- `src/stream_engine_base.hpp`: protected `io_error ()` accessor used by the above.
- `src/secure_allocator.hpp`: the allocator used without libsodium declares `rebind` and a
  converting constructor, which current libc++ requires. No change in behaviour.

Apart from the PING check, the first three carry forward the change that `chainflip-v0.9.2+2`
made to libzmq 4.3.2's `src/stream_engine.cpp`. `tests/heartbeat_io_error.rs` covers it (Linux
only).

To review the libzmq changes, unpack the tarball and run
`diff -ru zeromq-4.3.4 vendor/rust-zmq/zeromq-src/vendor`.

The upstream UBSan fixes in [ca8e30ed48](https://github.com/zeromq/libzmq/commit/ca8e30ed486c460d39abd881d6934b5805a870c0)
are also backported in `CMakeLists.txt`, `builds/cmake/platform.hpp.in`, `src/command.hpp`,
`src/yqueue.hpp` and `src/epoll.cpp`. CMake detects `posix_memalign`, command alignment matches
the queue allocator's support, and epoll event masks use unsigned integers. The upstream
executable-bit change to `src/yqueue.hpp` is omitted.

Two further upstream fixes are backported:

- `src/pipe.cpp`: [acef50b8b2](https://github.com/zeromq/libzmq/commit/acef50b8b21bd0e18851f891453e085d993a30aa)
  ([zeromq/libzmq#4853](https://github.com/zeromq/libzmq/pull/4853), fixing #4806), which stops
  `process_pipe_term_ack` freeing the inbound queue twice when a pipe is torn down.
- `CMakeLists.txt`: the cache-line size falls back to 64 when `getconf` prints `undefined`, as
  it does under qemu-user. This is the end state of upstream
  [48960c2293](https://github.com/zeromq/libzmq/commit/48960c229388980fafa4528f9e7511fca972ff3b) and
  [51a5a9cbe3](https://github.com/zeromq/libzmq/commit/51a5a9cbe315ab149357afe063e9e2d41f4c99a8), which matters here because
  the ca8e30ed48 backport aligns commands to that size.

## Licences

`zmq`, `zmq-sys` and `zeromq-src` are MIT/Apache-2.0. libzmq 4.3.4 is LGPL-3.0-or-later with a
static-linking exception: see `zeromq-src/vendor/COPYING.LESSER`.

## Updating

Replace `zeromq-src/vendor` with a verified upstream release tarball, re-apply the
modifications if upstream still needs them, update the table and checksums above, and run this
crate's tests on Linux with `cargo test --features vendored --no-fail-fast`.
