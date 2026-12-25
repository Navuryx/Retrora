use crate::config::normalize_base_url;
use crate::models::{
    AccountRow, ApiErrorEnvelope, BanRecord, FlagRecord, HealthResponse, LoginRequest,
    LoginResponse, MeResponse, MuteRecord, PublicServerStatusResponse, ReportRecord,
    RestrictRecord, ServiceStatusResponse, VoiceBanRecord,
};
use reqwest::blocking::{Client, RequestBuilder, Response};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::time::Duration;

#[derive(Clone)]
pub struct AdminClient {
    http: Client,
    base_url: String,
    token: String,
}

impl AdminClient {
    pub fn new(base_url: &str, token: &str) -> Result<Self, String> {
        let http = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| format!("Could not initialize HTTP client: {e}"))?;
        Ok(Self {
            http,
            base_url: normalize_base_url(base_url),
            token: token.trim().to_string(),
        })
    }

    pub fn endpoint(&self, path: &str) -> String {
        let trimmed = path.trim_start_matches('/');
        format!("{}/{}", self.base_url, trimmed)
    }

    fn authorized(&self, builder: RequestBuilder) -> Result<RequestBuilder, String> {
        if self.token.is_empty() {
            return Err("Sign in or configure an admin bearer token first.".to_string());
        }
        Ok(builder.bearer_auth(&self.token))
    }

    fn parse_json<T: DeserializeOwned>(response: Response) -> Result<T, String> {
        let status = response.status();
        let body = response
            .text()
            .map_err(|e| format!("Could not read server response: {e}"))?;
        if !status.is_success() {
            if let Ok(parsed) = serde_json::from_str::<ApiErrorEnvelope>(&body) {
                return Err(format!("{} ({})", parsed.error.message, parsed.error.code));
            }
            return Err(format!("HTTP {}: {}", status.as_u16(), body.trim()));
        }
        serde_json::from_str::<T>(&body)
            .map_err(|e| format!("Could not parse server response: {e}"))
    }

    fn parse_ok(response: Response) -> Result<(), String> {
        let _: serde_json::Value = Self::parse_json(response)?;
        Ok(())
    }

    pub fn login(&self, username: &str, password: &str) -> Result<LoginResponse, String> {
        let payload = LoginRequest {
            username: username.trim().to_string(),
            password: password.to_string(),
        };
        let response = self
            .http
            .post(self.endpoint("/api/v1/auth/login"))
            .json(&payload)
            .send()
            .map_err(|e| format!("Login request failed: {e}"))?;
        Self::parse_json(response)
    }

    pub fn me(&self) -> Result<MeResponse, String> {
        let request = self.authorized(self.http.get(self.endpoint("/api/v1/me")))?;
        let response = request
            .send()
            .map_err(|e| format!("Session check failed: {e}"))?;
        Self::parse_json(response)
    }

    pub fn list_accounts(&self, query: &str) -> Result<Vec<AccountRow>, String> {
        let needle = query.trim();
        let path = if needle.is_empty() {
            "/api/v1/admin/accounts".to_string()
        } else {
            format!("/api/v1/admin/accounts?q={}", encode_segment(needle))
        };
        let request = self.authorized(self.http.get(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Account lookup failed: {e}"))?;
        Self::parse_json(response)
    }

    pub fn set_admin(&self, target: &str, admin: bool) -> Result<(), String> {
        let path = format!("/api/v1/admin/accounts/{}/admin", encode_segment(target));
        let request = self.authorized(
            self.http
                .post(self.endpoint(&path))
                .json(&json!({ "admin": admin })),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not update admin flag: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn set_password(&self, target: &str, password: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/accounts/{}/password", encode_segment(target));
        let request = self.authorized(
            self.http
                .post(self.endpoint(&path))
                .json(&json!({ "password": password })),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not reset password: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn delete_account(&self, target: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/accounts/{}/delete", encode_segment(target));
        let request = self.authorized(self.http.post(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not delete account: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn message_player(&self, target: &str, message: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/accounts/{}/message", encode_segment(target));
        let request = self.authorized(
            self.http
                .post(self.endpoint(&path))
                .json(&json!({ "message": message.trim() })),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not send message: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn troll_player(&self, target: &str, action: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/accounts/{}/troll", encode_segment(target));
        let request = self.authorized(
            self.http
                .post(self.endpoint(&path))
                .json(&json!({ "action": action.trim() })),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not send troll action: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn list_bans(&self, include_all: bool) -> Result<Vec<BanRecord>, String> {
        let path = if include_all {
            "/api/v1/admin/bans?all=true"
        } else {
            "/api/v1/admin/bans"
        };
        let request = self.authorized(self.http.get(self.endpoint(path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not list bans: {e}"))?;
        Self::parse_json(response)
    }

    pub fn ban(&self, target: &str, reason: &str, days: Option<i64>) -> Result<(), String> {
        let request = self.authorized(self.http.post(self.endpoint("/api/v1/admin/bans")).json(
            &json!({
                "target": target.trim(),
                "reason": reason.trim(),
                "days": days,
            }),
        ))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not issue ban: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn lift_ban(&self, target: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/bans/{}/lift", encode_segment(target));
        let request = self.authorized(self.http.post(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not lift ban: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn list_mutes(&self) -> Result<Vec<MuteRecord>, String> {
        let request = self.authorized(self.http.get(self.endpoint("/api/v1/admin/mutes")))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not list mutes: {e}"))?;
        Self::parse_json(response)
    }

    pub fn mute(&self, target: &str, minutes: Option<i64>) -> Result<(), String> {
        let request = self.authorized(self.http.post(self.endpoint("/api/v1/admin/mutes")).json(
            &json!({
                "target": target.trim(),
                "minutes": minutes,
            }),
        ))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not issue text mute: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn lift_mute(&self, target: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/mutes/{}/lift", encode_segment(target));
        let request = self.authorized(self.http.post(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not lift text mute: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn list_voice_bans(&self) -> Result<Vec<VoiceBanRecord>, String> {
        let request = self.authorized(self.http.get(self.endpoint("/api/v1/admin/voice-bans")))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not list voice bans: {e}"))?;
        Self::parse_json(response)
    }

    pub fn voice_ban(&self, target: &str, minutes: Option<i64>) -> Result<(), String> {
        let request = self.authorized(
            self.http
                .post(self.endpoint("/api/v1/admin/voice-bans"))
                .json(&json!({
                    "target": target.trim(),
                    "minutes": minutes,
                })),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not issue voice ban: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn lift_voice_ban(&self, target: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/voice-bans/{}/lift", encode_segment(target));
        let request = self.authorized(self.http.post(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not lift voice ban: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn list_restricts(&self) -> Result<Vec<RestrictRecord>, String> {
        let request = self.authorized(self.http.get(self.endpoint("/api/v1/admin/restricts")))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not list public restrictions: {e}"))?;
        Self::parse_json(response)
    }

    pub fn restrict(&self, target: &str, minutes: Option<i64>) -> Result<(), String> {
        let request = self.authorized(
            self.http
                .post(self.endpoint("/api/v1/admin/restricts"))
                .json(&json!({
                    "target": target.trim(),
                    "minutes": minutes,
                })),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not restrict public play: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn lift_restrict(&self, target: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/restricts/{}/lift", encode_segment(target));
        let request = self.authorized(self.http.post(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not lift public restriction: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn list_reports(&self, status: Option<&str>) -> Result<Vec<ReportRecord>, String> {
        let path = match status.map(str::trim).filter(|s| !s.is_empty()) {
            Some(status) => format!("/api/v1/admin/reports?status={}", encode_segment(status)),
            None => "/api/v1/admin/reports".to_string(),
        };
        let request = self.authorized(self.http.get(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not list reports: {e}"))?;
        Self::parse_json(response)
    }

    pub fn resolve_report(&self, id: i64, status: &str) -> Result<(), String> {
        let path = format!("/api/v1/admin/reports/{id}/resolve");
        let request = self.authorized(
            self.http
                .post(self.endpoint(&path))
                .json(&json!({ "status": status })),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not resolve report: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn list_flags(&self, target: Option<&str>) -> Result<Vec<FlagRecord>, String> {
        let path = match target.map(str::trim).filter(|s| !s.is_empty()) {
            Some(target) => format!("/api/v1/admin/flags?target={}", encode_segment(target)),
            None => "/api/v1/admin/flags".to_string(),
        };
        let request = self.authorized(self.http.get(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not list cheat flags: {e}"))?;
        Self::parse_json(response)
    }

    pub fn clear_flags(&self, target: Option<&str>) -> Result<usize, String> {
        let payload = match target.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => json!({ "target": name }),
            None => json!({}),
        };
        let request = self.authorized(
            self.http
                .post(self.endpoint("/api/v1/admin/flags/clear"))
                .json(&payload),
        )?;
        let response = request
            .send()
            .map_err(|e| format!("Could not clear cheat flags: {e}"))?;
        let value: serde_json::Value = Self::parse_json(response)?;
        Ok(value
            .get("cleared")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize)
    }

    pub fn clear_flag(&self, id: i64) -> Result<(), String> {
        let path = format!("/api/v1/admin/flags/{id}/clear");
        let request = self.authorized(self.http.post(self.endpoint(&path)))?;
        let response = request
            .send()
            .map_err(|e| format!("Could not delete cheat flag: {e}"))?;
        Self::parse_ok(response)
    }

    pub fn health(&self) -> Result<HealthResponse, String> {
        let response = self
            .http
            .get(self.endpoint("/health"))
            .send()
            .map_err(|e| format!("Health request failed: {e}"))?;
        Self::parse_json(response)
    }

    pub fn service_status(&self) -> Result<ServiceStatusResponse, String> {
        let response = self
            .http
            .get(self.endpoint("/api/v1/status"))
            .send()
            .map_err(|e| format!("Service status request failed: {e}"))?;
        Self::parse_json(response)
    }

    pub fn public_server_status(&self) -> Result<PublicServerStatusResponse, String> {
        let response = self
            .http
            .get(self.endpoint("/public/status/servers"))
            .send()
            .map_err(|e| format!("Server status request failed: {e}"))?;
        Self::parse_json(response)
    }
}

pub fn encode_segment(input: &str) -> String {
    let mut out = String::new();
    for byte in input.trim().as_bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_endpoints_without_double_slashes() {
        let client = AdminClient::new("https://api.retrora.org/", "secret").unwrap();
        assert_eq!(
            client.endpoint("/api/v1/admin/bans"),
            "https://api.retrora.org/api/v1/admin/bans"
        );
        assert_eq!(client.endpoint("health"), "https://api.retrora.org/health");
    }

    #[test]
    fn encodes_path_segments_safely() {
        assert_eq!(encode_segment("Player One"), "Player%20One");
        assert_eq!(encode_segment("user@realm"), "user%40realm");
        assert_eq!(encode_segment("Valid_Name-1.0"), "Valid_Name-1.0");
    }

    #[test]
    fn rejects_authorized_calls_without_token() {
        let client = AdminClient::new("https://api.retrora.org", "").unwrap();
        assert!(client.me().unwrap_err().contains("token"));
        assert!(client.clear_flags(None).unwrap_err().contains("token"));
        assert!(client.clear_flag(1).unwrap_err().contains("token"));
    }
}
