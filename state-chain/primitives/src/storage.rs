use cf_core_definitions::Storage;
use codec::FullCodec;
use frame_support::StorageMap;

struct FrameStorage;

impl Storage for FrameStorage {
	type Single<A>;

	type Vec<A>;

	type BTreeMap<A, B>;

	type With<A: cf_core_definitions::AbstractState> = A::State<Self>;
}

struct StorageMapFunctions<A, B> {
	fn_get: fn(A) -> B,
}

const fn storage_map_ref<
	// Prefix,
	// Hasher,
	Key,
	Value,
	// QueryKind,
	// OnEmpty,
	// MaxValues,
	Map: StorageMap<Key, Value>,
>() -> StorageMapFunctions<Key, <Map as StorageMap<Key, Value>>::Query>
where
	// Prefix: StorageInstance,
	// Hasher: crate::hash::StorageHasher,
	Key: FullCodec,
	Value: FullCodec,
	// QueryKind: QueryKindTrait<Value, OnEmpty>,
	// OnEmpty: Get<QueryKind::Query> + 'static,
	// MaxValues: Get<Option<u32>>,
{
	StorageMapFunctions { fn_get: Map::get::<Key> }
}
