use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct LoginResponse {
    pub username: String,
    pub access: String,
    pub refresh: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct MeResponse {
    pub username: String,
    pub is_admin: bool,
}

fn default_platform() -> String {
    "Unknown".to_string()
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct AccountRow {
    pub id: i64,
    pub username: String,
    pub is_admin: bool,
    pub created_at: i64,
    pub profiles: i64,
    #[serde(default = "default_platform")]
    pub signup_platform: String,
    pub banned: bool,
    pub muted: bool,
    pub voice_banned: bool,
    pub restricted: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct BanRecord {
    pub id: i64,
    pub account_id: i64,
    pub username: String,
    pub reason: String,
    pub banned_by: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub lifted_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct MuteRecord {
    pub account_id: i64,
    pub username: String,
    pub until: Option<i64>,
    pub muted_by: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct VoiceBanRecord {
    pub account_id: i64,
    pub username: String,
    pub until: Option<i64>,
    pub banned_by: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct RestrictRecord {
    pub account_id: i64,
    pub username: String,
    pub reason: String,
    pub until: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ReportRecord {
    pub id: i64,
    pub reporter: String,
    pub target: String,
    pub reason: String,
    pub detail: String,
    pub created_at: i64,
    pub status: String,
    pub handled_by: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct FlagRecord {
    pub id: i64,
    pub account_id: i64,
    pub username: String,
    pub kind: String,
    pub detail: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub ok: bool,
    pub accounts: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ServiceStatusResponse {
    #[serde(default)]
    pub maintenance: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub notice: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct RegionStatus {
    pub id: String,
    pub name: String,
    pub status: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct PublicServerStatusResponse {
    #[serde(default)]
    pub regions: Vec<RegionStatus>,
    #[serde(default)]
    pub more_regions: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ApiErrorEnvelope {
    pub error: ApiErrorDetail,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ApiErrorDetail {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RacReasonPreset {
    Hacking,
    CrossTeaming,
    TextChatAbuse,
    VoiceChatAbuse,
    Custom,
}

impl RacReasonPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hacking => "RAC: Hacking / Cheating",
            Self::CrossTeaming => "RAC: Cross-Teaming",
            Self::TextChatAbuse => "RAC: Text Chat Abuse",
            Self::VoiceChatAbuse => "RAC: Voice Chat Abuse",
            Self::Custom => "Custom Reason",
        }
    }

    pub fn build_reason(self, custom: &str) -> String {
        let extra = custom.trim();
        match self {
            Self::Custom => extra.to_string(),
            _ => {
                if extra.is_empty() {
                    self.label().to_string()
                } else {
                    format!("{} - {}", self.label(), extra)
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrollAction {
    Confetti,
    Dance,
    Boing,
    Flip,
    Disco,
    FakeBan,
}

impl TrollAction {
    pub fn key(self) -> &'static str {
        match self {
            Self::Confetti => "confetti",
            Self::Dance => "dance",
            Self::Boing => "boing",
            Self::Flip => "flip",
            Self::Disco => "disco",
            Self::FakeBan => "fake_ban",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Confetti => "Confetti burst",
            Self::Dance => "Force emote",
            Self::Boing => "Low-gravity bounce",
            Self::Flip => "Upside-down screen",
            Self::Disco => "Disco strobe",
            Self::FakeBan => "Fake warning popup",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_rac_ban_reasons() {
        assert_eq!(
            RacReasonPreset::Hacking.build_reason(""),
            "RAC: Hacking / Cheating"
        );
        assert_eq!(
            RacReasonPreset::CrossTeaming.build_reason("Solo queue"),
            "RAC: Cross-Teaming - Solo queue"
        );
        assert_eq!(
            RacReasonPreset::Custom.build_reason("  Manual enforcement  "),
            "Manual enforcement"
        );
    }

    #[test]
    fn deserializes_account_and_moderation_records() {
        let account: AccountRow = serde_json::from_str(
            r#"{"id":7,"username":"PlayerOne","is_admin":false,"created_at":1700000000,"profiles":2,"banned":true,"muted":false,"voice_banned":true,"restricted":false}"#,
        )
        .unwrap();
        assert_eq!(account.username, "PlayerOne");
        assert_eq!(account.signup_platform, "Unknown");
        assert!(account.banned);
        assert!(account.voice_banned);

        let status: PublicServerStatusResponse = serde_json::from_str(
            r#"{"regions":[{"id":"europe","name":"Europe","status":"online"}],"more_regions":"coming_soon"}"#,
        )
        .unwrap();
        assert_eq!(status.regions.len(), 1);
        assert_eq!(status.regions[0].status, "online");
    }
}
