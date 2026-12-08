// Copyright 2025 Chainflip Labs GmbH
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

// ======= Eth Rpc Client =======

/// Average time it takes to mine a block on Ethereum.
pub const ETH_AVERAGE_BLOCK_TIME: Duration = Duration::from_secs(14);

// ======= Evm Rpc Clients =======

/// How long the broadcaster waits between checks that the node still knows about a transaction it
/// sent. Arbitrum and Bsc have a 2 minute broadcast timeout, so a dropped transaction must be
/// noticed well within it; the wait still leaves a load-balanced provider time to propagate it.
pub const ETH_SENT_TRANSACTION_CHECK_INTERVAL: Duration = Duration::from_secs(12);
pub const ARB_SENT_TRANSACTION_CHECK_INTERVAL: Duration = Duration::from_secs(4);
pub const BSC_SENT_TRANSACTION_CHECK_INTERVAL: Duration = Duration::from_secs(4);

// ======= Dot Rpc Client =======

pub const DOT_AVERAGE_BLOCK_TIME: Duration = Duration::from_secs(6);

// ======= Rpc Clients =======

pub const RPC_RETRY_CONNECTION_INTERVAL: Duration = Duration::from_secs(10);

// ======= Settings environment variables =======

pub const ETH_HTTP_ENDPOINT: &str = "ETH__RPC__HTTP_ENDPOINT";
pub const ETH_BACKUP_HTTP_ENDPOINT: &str = "ETH__BACKUP_RPC__HTTP_ENDPOINT";

pub const ARB_HTTP_ENDPOINT: &str = "ARB__RPC__HTTP_ENDPOINT";
pub const ARB_BACKUP_HTTP_ENDPOINT: &str = "ARB__BACKUP_RPC__HTTP_ENDPOINT";

pub const BSC_HTTP_ENDPOINT: &str = "BSC__RPC__HTTP_ENDPOINT";
pub const BSC_BACKUP_HTTP_ENDPOINT: &str = "BSC__BACKUP_RPC__HTTP_ENDPOINT";

pub const BTC_HTTP_ENDPOINT: &str = "BTC__RPC__HTTP_ENDPOINT";
pub const BTC_RPC_USER: &str = "BTC__RPC__BASIC_AUTH_USER";
pub const BTC_RPC_PASSWORD: &str = "BTC__RPC__BASIC_AUTH_PASSWORD";

pub const BTC_BACKUP_HTTP_ENDPOINT: &str = "BTC__BACKUP_RPC__HTTP_ENDPOINT";
pub const BTC_BACKUP_RPC_USER: &str = "BTC__BACKUP_RPC__BASIC_AUTH_USER";
pub const BTC_BACKUP_RPC_PASSWORD: &str = "BTC__BACKUP_RPC__BASIC_AUTH_PASSWORD";

pub const SOL_HTTP_ENDPOINT: &str = "SOL__RPC__HTTP_ENDPOINT";

pub const SOL_BACKUP_HTTP_ENDPOINT: &str = "SOL__BACKUP_RPC__HTTP_ENDPOINT";

pub const HUB_WS_ENDPOINT: &str = "HUB__RPC__WS_ENDPOINT";
pub const HUB_HTTP_ENDPOINT: &str = "HUB__RPC__HTTP_ENDPOINT";

pub const HUB_BACKUP_WS_ENDPOINT: &str = "HUB__BACKUP_RPC__WS_ENDPOINT";
pub const HUB_BACKUP_HTTP_ENDPOINT: &str = "HUB__BACKUP_RPC__HTTP_ENDPOINT";

pub const TRON_HTTP_ENDPOINT: &str = "TRON__RPC__HTTP_ENDPOINT";
pub const TRON_JSON_RPC_ENDPOINT: &str = "TRON__RPC__JSON_RPC_ENDPOINT";

pub const TRON_BACKUP_HTTP_ENDPOINT: &str = "TRON__BACKUP_RPC__HTTP_ENDPOINT";
pub const TRON_BACKUP_JSON_RPC_ENDPOINT: &str = "TRON__BACKUP_RPC__JSON_RPC_ENDPOINT";

/// IP Address and port on which we listen for incoming p2p connections
pub const NODE_P2P_IP_ADDRESS: &str = "NODE_P2P__IP_ADDRESS";
pub const NODE_P2P_PORT: &str = "NODE_P2P__PORT";

/// Base path for all files
pub const CONFIG_ROOT: &str = "CF_CONFIG_ROOT";
pub const DEFAULT_CONFIG_ROOT: &str = "/etc/chainflip";
