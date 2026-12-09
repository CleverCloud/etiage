use serde::{Deserialize, Serialize};

/// One measurement: free space at an instant, and how many `rustc`
/// processes were visible then.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub instant: u64,
    /// On-disk and MCP key stays `libres`.
    #[serde(rename = "libres")]
    pub free: u64,
    pub total: u64,
    pub rustc: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_roundtrips_through_json_with_the_french_free_key() {
        let sample = Sample {
            instant: 17,
            free: 400 * crate::GIB,
            total: 1_862 * crate::GIB,
            rustc: 3,
        };
        let json = serde_json::to_string(&sample).unwrap();
        assert!(json.contains("\"libres\""));
        let again: Sample = serde_json::from_str(&json).unwrap();
        assert_eq!(sample, again);
    }
}
