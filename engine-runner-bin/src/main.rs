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

use anyhow::bail;
use engine_upgrade_utils::{CStrArray, NEW_VERSION};

#[engine_proc_macros::link_engine_library_version("2.3.11")]
extern "C" {
	fn cfe_entrypoint(
		c_args: engine_upgrade_utils::CStrArray,
		start_from: u32,
	) -> engine_upgrade_utils::ExitStatus;
}

// Engine compatibility with the runtime depends on the major and minor version only, so a runtime
// that this engine can't run with yet can't be served by an earlier engine of the same minor
// series either. The runner therefore runs this version's engine only.
fn main() -> anyhow::Result<()> {
	let exit_status = cfe_entrypoint(
		CStrArray::from_rust_strings(&std::env::args().collect::<Vec<String>>())?,
		engine_upgrade_utils::NO_START_FROM,
	);

	match exit_status.status_code {
		engine_upgrade_utils::NO_LONGER_COMPATIBLE => bail!(
			"You need to update your CFE. The current version of the CFE you are running is not compatible with the latest runtime update."
		),
		engine_upgrade_utils::NOT_YET_COMPATIBLE => bail!(
			"Version {NEW_VERSION} is not yet compatible with the runtime. Run the latest CFE release for the current runtime until the runtime is upgraded."
		),
		_ => bail!("The engine has exited with exit status: {:?}", exit_status),
	}
}

#[cfg(test)]
mod tests {

	use engine_upgrade_utils::ERROR_READING_SETTINGS;

	use super::*;

	#[test]
	fn all_settings_can_be_provided_as_args() {
		// create temporary file
		let tempdir = tempfile::TempDir::new().unwrap();
		let config_root = tempdir.path();

		// create settings file
		let settings_file = config_root.join("config/Settings.toml");
		std::fs::create_dir_all(settings_file.parent().unwrap()).unwrap();
		// Create an empty Settings.toml file
		// This is necessarily because if we set a custom config root, the settings file must exist.
		std::fs::write(settings_file, "").unwrap();

		let config_root_str = config_root.to_str().unwrap();

		let some_file = "some_file";
		let some_file_path = tempdir.path().join(some_file);
		// create some_file
		std::fs::write(some_file_path, "").unwrap();

		let rust_args = vec![
			"my-file-name".to_string(),
			format!("--config-root={config_root_str}"),
			// SC
			"--state_chain.ws_endpoint=ws://localhost:3112".to_string(),
			format!("--state_chain.signing_key_file={some_file}"),
			// Eth
			format!("--eth.private_key_file={some_file}"),
			"--eth.rpc.http_endpoint=http://localhost:8545".to_string(),
			"--eth.backup_rpc.http_endpoint=http://localhost:8546".to_string(),
			// Arb
			format!("--arb.private_key_file={some_file}"),
			"--arb.rpc.http_endpoint=http://localhost:8545".to_string(),
			"--arb.backup_rpc.http_endpoint=http://localhost:8546".to_string(),
			// Btc
			"--btc.rpc.http_endpoint=http://localhost:8545".to_string(),
			"--btc.rpc.basic_auth_user=user".to_string(),
			"--btc.rpc.basic_auth_password=password".to_string(),
			"--btc.backup_rpc.http_endpoint=http://localhost:8546".to_string(),
			"--btc.backup_rpc.basic_auth_user=user".to_string(),
			"--btc.backup_rpc.basic_auth_password=password".to_string(),
			// Sol
			"--sol.rpc.http_endpoint=http://localhost:8899".to_string(),
			"--sol.backup_rpc.http_endpoint=http://localhost:8899".to_string(),
			// Hub
			// Legacy WS flags must remain accepted while 2.2 and 2.3 share arguments.
			"--hub.rpc.ws_endpoint=ws://localhost:8545".to_string(),
			"--hub.backup_rpc.ws_endpoint=ws://localhost:8546".to_string(),
			"--hub.rpc.http_endpoint=http://localhost:8545".to_string(),
			"--hub.backup_rpc.http_endpoint=http://localhost:8546".to_string(),
			// Tron
			format!("--tron.private_key_file={some_file}"),
			"--tron.rpc.http_endpoint=http://localhost:8090/wallet".to_string(),
			"--tron.rpc.json_rpc_endpoint=http://localhost:8091/jsonrpc".to_string(),
			"--tron.backup_rpc.http_endpoint=http://localhost:8090/wallet".to_string(),
			"--tron.backup_rpc.json_rpc_endpoint=http://localhost:8091/jsonrpc".to_string(),
			// Bsc
			"--bsc.private_key_file".to_string(),
			some_file.to_string(),
			"--bsc.rpc.http_endpoint".to_string(),
			"http://localhost:8549".to_string(),
			"--bsc.backup_rpc.http_endpoint".to_string(),
			"http://localhost:8550".to_string(),
			// p2p
			format!("--p2p.node_key_file={some_file}"),
			"--p2p.ip_address=0.1.2.3".to_string(),
			"--p2p.port=1234".to_string(),
			"--p2p.allow_local_ip=true".to_string(),
			// Health
			"--health_check.hostname=localhost".to_string(),
			"--health_check.port=1234".to_string(),
			// prometheus
			"--prometheus.hostname=localhost".to_string(),
			"--prometheus.port=1234".to_string(),
			// signing db
			"--signing.db_file=/some/some_database.db".to_string(),
			// Logging
			"--logging.span_lifecycle".to_string(),
			"--logging.command_server_port=1234".to_string(),
		];

		// There should be no error reading settings error - it will likely error due to no
		// connection, but settings should be ok since all args are provided in command line args.
		assert_ne!(
			cfe_entrypoint(
				CStrArray::from_rust_strings(&rust_args).unwrap(),
				engine_upgrade_utils::NO_START_FROM,
			)
			.status_code,
			ERROR_READING_SETTINGS
		);
	}
}
