// Copyright 2026 Chainflip Labs GmbH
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

use proc_macro2::TokenStream;
use quote::quote;
use syn::DeriveInput;

pub fn expand(item: DeriveInput) -> TokenStream {
	let common_derives = if item.generics.type_params().next().is_some() {
		quote! { #[derive_where::derive_where(Clone, Debug, PartialEq;)] }
	} else {
		quote! { #[derive(Clone, Debug, PartialEq)] }
	};
	let type_params = item.generics.type_params().map(|param| &param.ident);
	quote! {
		#common_derives
		#[derive(codec::Encode, codec::Decode, codec::DecodeWithMemTracking, scale_info::TypeInfo)]
		#[codec(encode_bound())]
		#[codec(decode_bound())]
		#[codec(decode_with_mem_tracking_bound())]
		#[scale_info(bounds())]
		#[scale_info(skip_type_params(#(#type_params),*))]
		#item
	}
}
