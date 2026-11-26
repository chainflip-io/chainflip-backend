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

use std::env;

use engine_upgrade_utils::{
	build_helpers::toml_with_package_version, ENGINE_LIB_PREFIX, NEW_VERSION,
};

fn main() {
	// === Ensure the runner runs the linker checks at compile time ===

	let out_dir = std::env::var("OUT_DIR").unwrap();

	let lib_dir = std::path::Path::new(&out_dir)
		.parent()
		.unwrap()
		.parent()
		.unwrap()
		.parent()
		.unwrap() // target/debug or target/release
		.join("deps");

	let lib_dir_str = lib_dir.to_str().unwrap();

	println!("cargo:rustc-link-search=native={lib_dir_str}");

	let new_version_suffix = NEW_VERSION.replace('.', "_");

	println!("cargo:rustc-link-lib=dylib={}{}", ENGINE_LIB_PREFIX, new_version_suffix);

	if env::var("TARGET").unwrap().contains("apple") {
		// === For local testing on Mac ===
		// The new dylib is in the ./deps subfolder.
		println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/deps");
	} else {
		// === For local testing on Linux ===
		// The new dylib is in the ./deps subfolder.
		println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/deps");

		// === For releasing ===
		// This path is where we store the libraries in the docker image, and as part of the apt
		// installation.
		println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/chainflip-engine");
		// For docker
		println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/local/lib");
	}

	// ===  Sanity check that the the assets have an item with the matching version. ===

	let (cargo_toml, package_version) = toml_with_package_version();

	assert_eq!(package_version, NEW_VERSION);

	let deb_assets: Vec<Vec<String>> = cargo_toml
		.get("package")
		.unwrap()
		.get("metadata")
		.unwrap()
		.get("deb")
		.unwrap()
		.get("assets")
		.unwrap()
		.clone()
		.try_into()
		.unwrap();

	let flat_deb_assets = deb_assets.iter().flatten().collect::<Vec<_>>();

	let count = flat_deb_assets
		.iter()
		.filter(|asset| asset.contains(&new_version_suffix))
		.count();
	assert!(
		count == 2,
		"Expected to find two deb asset paths with the version suffix '{}' in the Cargo.toml but found {}.",
		new_version_suffix,
		count,
	);

	// Within a minor series the runner never falls back to another engine version, so the
	// package carries this version's library only.
	let lib_asset_count = flat_deb_assets
		.iter()
		.filter(|asset| asset.contains(&format!("usr/lib/chainflip-engine/lib{ENGINE_LIB_PREFIX}")))
		.count();
	assert!(
		lib_asset_count == 1,
		"Expected the deb assets to install one engine library but found {lib_asset_count}.",
	);
}
