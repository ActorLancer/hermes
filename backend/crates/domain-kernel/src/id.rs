use core::marker::PhantomData;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TypedUuid<T> {
    value: Uuid,
    #[serde(skip)]
    _marker: PhantomData<T>,
}

impl<T> TypedUuid<T> {
    pub fn new() -> Self {
        Self {
            value: Uuid::now_v7(),
            _marker: PhantomData,
        }
    }

    pub fn from_uuid(value: Uuid) -> Self {
        Self {
            value,
            _marker: PhantomData,
        }
    }

    pub fn as_uuid(&self) -> Uuid {
        self.value
    }
}

impl<T> Default for TypedUuid<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::TypedUuid;
    use uuid::Uuid;

    #[derive(Debug, Clone, Copy)]
    struct DemoTag;

    #[test]
    fn new_generates_non_nil_uuid() {
        let id = TypedUuid::<DemoTag>::new();
        assert_ne!(id.as_uuid(), Uuid::nil());
        assert_eq!(id.as_uuid().get_version_num(), 7);
    }

    #[test]
    fn from_uuid_keeps_original_value() {
        let raw = Uuid::new_v4();
        let id = TypedUuid::<DemoTag>::from_uuid(raw);
        assert_eq!(id.as_uuid(), raw);
    }

    #[test]
    fn serde_roundtrip_preserves_uuid() {
        let id = TypedUuid::<DemoTag>::new();
        let encoded = serde_json::to_string(&id).expect("serialization should succeed");
        let decoded: TypedUuid<DemoTag> =
            serde_json::from_str(&encoded).expect("deserialization should succeed");

        assert_eq!(decoded.as_uuid(), id.as_uuid());
    }
}
