//! The single rule of capability grants (`ST-R03`, `ST-R14`–`ST-R16`, `4-Q57`).
//!
//! Every tool path checks grants here. The public `authorize_sky_capability` of slice `4f`
//! will call this same function, so the rule is never written twice.

use super::{ExecutorSkyPolicy, SkyCapability, ToolErrorCode, ToolErrorEnvelope};

/// The refusal code of a missing grant: a search type, a Star kind, or a whole tool.
pub(crate) fn refusal_code(required: &SkyCapability) -> ToolErrorCode {
    match required {
        SkyCapability::Search(_) => ToolErrorCode::TypeNotGranted,
        SkyCapability::ProposeStarsUpsert(_) | SkyCapability::ProposeStarsDelete(_) => {
            ToolErrorCode::KindNotGranted
        }
        SkyCapability::ReadStar
        | SkyCapability::ProposeConstellationEnsure(_)
        | SkyCapability::ProposeConstellationInspect(_)
        | SkyCapability::ProposeConstellationSetProse(_) => ToolErrorCode::ToolNotGranted,
    }
}

/// Grants `required` only when the policy lists it exactly; the grant of one operation never
/// implies another (an upsert grant does not authorize a delete, `ST-R16`).
pub(crate) fn check_capability(
    policy: &ExecutorSkyPolicy,
    required: &SkyCapability,
) -> Result<(), ToolErrorEnvelope> {
    if policy.capabilities.contains(required) {
        Ok(())
    } else {
        Err(ToolErrorEnvelope::of(refusal_code(required)))
    }
}

/// The grant identifier recorded in `capability_uses` (`ADR-043`, `ST-R03`).
pub(crate) fn capability_id(capability: &SkyCapability) -> String {
    fn wire<T: serde::Serialize>(value: &T) -> String {
        serde_json::to_value(value)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
    match capability {
        SkyCapability::Search(kind) => format!("mcp:ikore/search:{}", wire(kind)),
        SkyCapability::ReadStar => "mcp:ikore/read_star".to_owned(),
        SkyCapability::ProposeStarsUpsert(kind) => {
            format!("mcp:ikore/propose_stars:{}", wire(kind))
        }
        SkyCapability::ProposeStarsDelete(kind) => {
            format!("mcp:ikore/propose_stars:delete:{}", wire(kind))
        }
        SkyCapability::ProposeConstellationEnsure(kind) => {
            format!("mcp:ikore/propose_constellation:ensure:{}", wire(kind))
        }
        SkyCapability::ProposeConstellationInspect(kind) => {
            format!("mcp:ikore/propose_constellation:inspect:{}", wire(kind))
        }
        SkyCapability::ProposeConstellationSetProse(kind) => {
            format!("mcp:ikore/propose_constellation:set_prose:{}", wire(kind))
        }
    }
}
