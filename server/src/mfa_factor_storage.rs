//! Durable factor-secret primitives. Deliberately not connected to live auth.
use ring::{aead, rand::{SecureRandom, SystemRandom}};
use rusqlite::{Connection, OptionalExtension, params};
use std::num::NonZeroU64;

#[derive(Debug)]
pub(crate) enum StoreError {
    Crypto,
    Database,
}
impl From<rusqlite::Error> for StoreError {
    fn from(_: rusqlite::Error) -> Self { Self::Database }
}

pub(crate) struct FactorStore {
    db: Connection,
    key: aead::LessSafeKey,
}

fn binding(account: NonZeroU64, epoch: u64) -> [u8; 37] {
    let mut data = [0u8; 37];
    data[..21].copy_from_slice(b"retrora:mfa:seed:v1::");
    data[21..29].copy_from_slice(&account.get().to_be_bytes());
    data[29..37].copy_from_slice(&epoch.to_be_bytes());
    data
}

/// Only produced when an authenticated, current one-use challenge is reserved.
/// The caller must verify the authenticator code before committing this attempt.
pub(crate) struct LoginAttempt {
    account: NonZeroU64,
    epoch: u64,
    digest: [u8; 32],
}

/// Internal assurance only, never an access or refresh token.
pub(crate) struct FactorAssurance {
    account: NonZeroU64,
    epoch: u64,
    verified_at: i64,
}

impl FactorAssurance {
    pub(crate) fn from_verified(account: NonZeroU64, epoch: u64, now: i64) -> Self {
        Self { account, epoch, verified_at: now }
    }

    /// Move-only capability, constructible only by successful factor verification
    /// and durable consumption. Never accept an epoch from a client in its place.
    pub(super) fn into_fresh_epoch(self, account: NonZeroU64, now: i64) -> Option<u64> {
        let age = now.checked_sub(self.verified_at)?;
        (self.account == account && (0..=10).contains(&age)).then_some(self.epoch)
    }
}

fn totp_text(seed: &[u8; 20], step: u64) -> [u8; 6] {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, seed);
    let tag = ring::hmac::sign(&key, &step.to_be_bytes());
    let tag = tag.as_ref();
    let offset = (tag[19] & 15) as usize;
    let mut value = (u32::from_be_bytes(tag[offset..offset+4].try_into().unwrap()) & 0x7fff_ffff) % 1_000_000;
    let mut out = [b'0'; 6];
    for digit in out.iter_mut().rev() {
        *digit += (value % 10) as u8;
        value /= 10;
    }
    out
}

fn recovery_digest(account: NonZeroU64, epoch: u64, salt: &[u8], code: &[u8]) -> ring::digest::Digest {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(b"retrora:mfa:recovery:v1::");
    ctx.update(&account.get().to_be_bytes());
    ctx.update(&epoch.to_be_bytes());
    ctx.update(salt);
    ctx.update(code);
    ctx.finish()
}

const MFA_REFRESH_LIFETIME: i64 = 30 * 24 * 60 * 60;
fn mfa_refresh_token() -> Result<String, StoreError> {
    let mut bytes = [0u8;32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| StoreError::Crypto)?;
    Ok(format!("mfa1.{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

impl FactorStore {
    pub(crate) fn issue_mfa_refresh(&self, id: NonZeroU64, proof: FactorAssurance, now: i64)
        -> Result<Option<String>, StoreError> {
        let Some(epoch) = proof.into_fresh_epoch(id, now) else { return Ok(None) };
        let Some(expires) = now.checked_add(MFA_REFRESH_LIFETIME).filter(|_| now >= 0) else { return Ok(None) };
        if self.load(id, epoch)?.is_none() { return Ok(None) }
        let token = mfa_refresh_token()?;
        let digest = ring::digest::digest(&ring::digest::SHA256, token.as_bytes());
        let n = self.db.execute(
            "INSERT INTO mfa_refresh_v1(digest,account,epoch,expires)
             SELECT ?1,account,epoch,?4 FROM mfa_factor_v1 WHERE account=?2 AND epoch=?3",
            params![digest.as_ref(), id.get().to_be_bytes(), epoch.to_be_bytes(), expires],
        )?;
        Ok((n == 1).then_some(token))
    }

    /// Returns authenticated account and factor provenance from the database.
    /// Never reinterpret a rejected authenticator refresh as an ordinary token.
    pub(crate) fn rotate_mfa_refresh(&mut self, old: &str, now: i64)
        -> Result<Option<(String, NonZeroU64, u64)>, StoreError> {
        let Some(tail) = old.strip_prefix("mfa1.") else { return Ok(None) };
        if now < 0 || tail.len()!=64 ||
            !tail.bytes().all(|ch| matches!(ch, b'0'..=b'9' | b'a'..=b'f')) { return Ok(None) }
        let next = mfa_refresh_token()?;
        let prior = ring::digest::digest(&ring::digest::SHA256, old.as_bytes());
        let replacement = ring::digest::digest(&ring::digest::SHA256, next.as_bytes());
        let tx = self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row = tx.query_row(
            "DELETE FROM mfa_refresh_v1 WHERE digest=?1 AND expires>?2 AND EXISTS(
                SELECT 1 FROM mfa_factor_v1 AS f WHERE
                f.account=mfa_refresh_v1.account AND f.epoch=mfa_refresh_v1.epoch)
             RETURNING account,epoch,expires",
            params![prior.as_ref(), now],
            |r| Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,i64>(2)?)),
        ).optional()?;
        let Some((who, epoch, expires)) = row else { return Ok(None) };
        let id = NonZeroU64::new(u64::from_be_bytes(who.as_slice().try_into()
            .map_err(|_| StoreError::Database)?)).ok_or(StoreError::Database)?;
        let generation = u64::from_be_bytes(epoch.as_slice().try_into().map_err(|_| StoreError::Database)?);
        // Authenticate the currently enrolled factor using the configured key
        // inside the same transaction. On failure the DELETE rolls back.
        let (nonce, mut sealed): (Vec<u8>, Vec<u8>) = tx.query_row(
            "SELECT nonce,sealed FROM mfa_factor_v1 WHERE account=?1 AND epoch=?2",
            params![who, epoch], |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let nonce = aead::Nonce::try_assume_unique_for_key(&nonce).map_err(|_| StoreError::Crypto)?;
        let decoded_size = self.key.open_in_place(nonce,
            aead::Aad::from(binding(id, generation)), &mut sealed).map_err(|_| StoreError::Crypto)?.len();
        sealed.fill(0);
        if decoded_size != 20 { return Err(StoreError::Crypto) }
        tx.execute("INSERT INTO mfa_refresh_v1 VALUES(?1,?2,?3,?4)",
            params![replacement.as_ref(), who, epoch, expires])?;
        tx.commit()?;
        Ok(Some((next,id,generation)))
    }

    /// Staging issuer boundary: primary auth is already resolved to an immutable
    /// account and epoch. Callers must enforce account/IP admission before here.
    pub(crate) fn verify_login(&mut self, account: NonZeroU64, epoch: u64,
                               digest: [u8; 32], code: &[u8], now: i64) -> Result<Option<FactorAssurance>, StoreError> {
        let Some(attempt) = self.reserve_login_attempt(account, epoch, digest, now)? else { return Ok(None) };
        if code.len() != 6 || !code.iter().all(u8::is_ascii_digit) { return Ok(None) }
        let Some(seed) = self.load(account, epoch)? else { return Ok(None) };
        let step = u64::try_from(now).map_err(|_| StoreError::Database)? / 30;
        let mut found = None;
        for candidate in step.saturating_sub(1)..=step+1 {
            #[allow(deprecated)]
            let valid = ring::constant_time::verify_slices_are_equal(&totp_text(&seed, candidate), code).is_ok();
            if valid { found = Some(candidate); }
        }
        let Some(verified_step) = found else { return Ok(None) };
        if !self.commit_verified_step(attempt, verified_step, now)? { return Ok(None) }
        Ok(Some(FactorAssurance { account, epoch, verified_at: now }))
    }

    /// The staging issuer checks the assurance immediately before issuing an
    /// account-bound session. It is consumed by value and is not cacheable.
    pub(crate) fn authorize_staging_issuance(&self, account: NonZeroU64, epoch: u64,
                                            assurance: FactorAssurance, now: i64) -> Result<bool, StoreError> {
        if assurance.account != account || assurance.epoch != epoch ||
            now.checked_sub(assurance.verified_at).is_none_or(|age| !(0..=10).contains(&age)) {
            return Ok(false);
        }
        Ok(self.load(account, epoch)?.is_some())
    }
    // Staging only: domain separation lives in the issuer's audience; the
    // durable registry stores a digest, never the signed bearer itself.
    pub(crate) fn register_staging_session(&self, account: NonZeroU64, epoch: u64,
                                            token: &str, expires: i64) -> Result<bool, StoreError> {
        let digest = ring::digest::digest(&ring::digest::SHA256, token.as_bytes());
        Ok(self.db.execute(
            "INSERT INTO mfa_staging_session_v1(digest,account,epoch,expires)
             SELECT ?1,account,epoch,?4 FROM mfa_factor_v1 WHERE account=?2 AND epoch=?3
             ON CONFLICT(digest) DO NOTHING",
            params![digest.as_ref(), account.get().to_be_bytes(), epoch.to_be_bytes(), expires],
        )? == 1)
    }

    pub(crate) fn staging_session_current(&self, account: NonZeroU64, epoch: u64,
                                           token: &str, now: i64) -> Result<bool, StoreError> {
        let digest = ring::digest::digest(&ring::digest::SHA256, token.as_bytes());
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mfa_staging_session_v1 AS s
             JOIN mfa_factor_v1 AS f ON f.account=s.account AND f.epoch=s.epoch
             WHERE s.digest=?1 AND s.account=?2 AND s.epoch=?3 AND s.expires>?4)",
            params![digest.as_ref(), account.get().to_be_bytes(), epoch.to_be_bytes(), now],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn revoke_staging_session(&self, account: NonZeroU64, token: &str) -> Result<bool, StoreError> {
        let digest = ring::digest::digest(&ring::digest::SHA256, token.as_bytes());
        Ok(self.db.execute("DELETE FROM mfa_staging_session_v1 WHERE digest=?1 AND account=?2",
            params![digest.as_ref(), account.get().to_be_bytes()])? == 1)
    }

    // Private staging only. Caller supplies a freshly authenticated account;
    // the raw seed is returned only for local setup rendering.
    pub(crate) fn begin_enrollment(&self, account: NonZeroU64, epoch: u64, now: i64) -> Result<Option<[u8;20]>, StoreError> {
        let Some(expires) = now.checked_add(600).filter(|_| now >= 0) else { return Ok(None) };
        let (mut nonce, mut seed) = ([0u8;12], [0u8;20]);
        let rng = SystemRandom::new();
        rng.fill(&mut nonce).map_err(|_| StoreError::Crypto)?;
        rng.fill(&mut seed).map_err(|_| StoreError::Crypto)?;
        let mut sealed = seed.to_vec();
        self.key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(binding(account, epoch)), &mut sealed).map_err(|_| StoreError::Crypto)?;
        // Allow replacing a stale unverified pending enrollment after fresh password auth;
        // still strictly refuse if an active factor is already enabled in mfa_factor_v1.
        let inserted = self.db.execute(
            "INSERT INTO mfa_enrollment_v1(account,epoch,nonce,sealed,expires)
             SELECT ?1,?2,?3,?4,?5 WHERE NOT EXISTS(SELECT 1 FROM mfa_factor_v1 WHERE account=?1)
             ON CONFLICT(account) DO UPDATE SET epoch=excluded.epoch,nonce=excluded.nonce,
             sealed=excluded.sealed,expires=excluded.expires",
            params![account.get().to_be_bytes(), epoch.to_be_bytes(), nonce, sealed, expires],
        )?;
        Ok((inserted == 1).then_some(seed))
    }

    pub(crate) fn cancel_enrollment(&self, account: NonZeroU64, epoch: u64) -> Result<bool, StoreError> {
        Ok(self.db.execute("DELETE FROM mfa_enrollment_v1 WHERE account=?1 AND epoch=?2",
            params![account.get().to_be_bytes(), epoch.to_be_bytes()])? == 1)
    }

    pub(crate) fn finish_enrollment(&mut self, account: NonZeroU64, epoch: u64, code: &[u8], now: i64) -> Result<bool, StoreError> {
        if now < 0 { return Ok(false) }
        let account_blob = account.get().to_be_bytes();
        let epoch_blob = epoch.to_be_bytes();
        let tx = self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Consume the encrypted pending row even if this confirmation is wrong.
        let row = tx.query_row(
            "DELETE FROM mfa_enrollment_v1 WHERE account=?1 AND epoch=?2 AND expires>?3 RETURNING nonce,sealed",
            params![account_blob, epoch_blob, now],
            |r| Ok((r.get::<_,Vec<u8>>(0)?, r.get::<_,Vec<u8>>(1)?)),
        ).optional()?;
        let Some((nonce, sealed)) = row else { return Ok(false) };
        let mut plain = sealed.clone();
        self.key.open_in_place(aead::Nonce::try_assume_unique_for_key(&nonce).map_err(|_| StoreError::Crypto)?,
            aead::Aad::from(binding(account, epoch)), &mut plain).map_err(|_| StoreError::Crypto)?;
        // open_in_place returns a shorter borrowed slice; AES-GCM leaves tag storage in the buffer.
        let seed: [u8;20] = plain[..20].try_into().map_err(|_| StoreError::Crypto)?;
        let step = u64::try_from(now).map_err(|_| StoreError::Database)? / 30;
        let mut matched_step = None;
        for candidate in step.saturating_sub(1)..=step + 1 {
            #[allow(deprecated)]
            let valid = ring::constant_time::verify_slices_are_equal(&totp_text(&seed, candidate), code).is_ok();
            if valid { matched_step = Some(candidate); }
        }
        let applied = if let Some(verified_step) = matched_step {
            tx.execute(
                "INSERT INTO mfa_factor_v1(account,epoch,nonce,sealed,last_step)
                 VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account) DO NOTHING",
                params![account_blob, epoch_blob, nonce, sealed, verified_step as i64],
            )? == 1
        } else {
            false
        };
        tx.commit()?;
        Ok(applied)
    }

    /// Private staging: disclose one high-entropy recovery code once after a fresh
    /// verified authenticator assertion. An old or already-issued factor cannot reissue it.
    pub(crate) fn issue_recovery_code(&self, account: NonZeroU64, epoch: u64,
                                       assurance: FactorAssurance, now: i64) -> Result<Option<String>, StoreError> {
        if !self.authorize_staging_issuance(account, epoch, assurance, now)? { return Ok(None) }
        let (mut secret, mut salt) = ([0u8;16], [0u8;16]);
        let rng = SystemRandom::new();
        rng.fill(&mut secret).map_err(|_| StoreError::Crypto)?;
        rng.fill(&mut salt).map_err(|_| StoreError::Crypto)?;
        let code: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let digest = recovery_digest(account, epoch, &salt, code.as_bytes());
        let written = self.db.execute(
            "INSERT INTO mfa_recovery_v1(account,epoch,salt,digest)
             SELECT account,epoch,?3,?4 FROM mfa_factor_v1 WHERE account=?1 AND epoch=?2
             ON CONFLICT(account,epoch) DO NOTHING",
            params![account.get().to_be_bytes(), epoch.to_be_bytes(), salt, digest.as_ref()],
        )?;
        Ok((written == 1).then_some(code))
    }

    /// Caller has already verified the primary factor and admission rate limits.
    /// Consume a fresh login challenge first even for a wrong recovery code.
    pub(crate) fn verify_recovery(&mut self, account: NonZeroU64, epoch: u64,
                                  challenge: [u8;32], code: &[u8], now: i64) -> Result<Option<FactorAssurance>, StoreError> {
        let Some(attempt) = self.reserve_login_attempt(account, epoch, challenge, now)? else { return Ok(None) };
        if code.len() != 32 || !code.iter().all(|b| matches!(*b, b'0'..=b'9' | b'a'..=b'f')) { return Ok(None) }
        // Refuse recovery with unavailable/wrong seed encryption key.
        if self.load(account, epoch)?.is_none() { return Ok(None) }
        let (who, generation) = (account.get().to_be_bytes(), epoch.to_be_bytes());
        let tx = self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row = tx.query_row(
            "SELECT salt,digest FROM mfa_recovery_v1 WHERE account=?1 AND epoch=?2 AND used=0",
            params![who, generation],
            |r| Ok((r.get::<_,Vec<u8>>(0)?, r.get::<_,Vec<u8>>(1)?)),
        ).optional()?;
        let Some((salt, prior)) = row else { return Ok(None) };
        let digest = recovery_digest(account, epoch, &salt, code);
        #[allow(deprecated)]
        let matched = ring::constant_time::verify_slices_are_equal(digest.as_ref(), &prior).is_ok();
        if !matched { return Ok(None) }
        let changed = tx.execute(
            "UPDATE mfa_login_challenge_v1 SET state=2
             WHERE digest=?1 AND account=?2 AND epoch=?3 AND expires>?4 AND state=1
             AND EXISTS(SELECT 1 FROM mfa_factor_v1 WHERE account=?2 AND epoch=?3)",
            params![attempt.digest, who, generation, now],
        )?;
        if changed != 1 { return Ok(None) }
        if tx.execute("UPDATE mfa_recovery_v1 SET used=1 WHERE account=?1 AND epoch=?2 AND used=0",
                      params![who, generation])? != 1 { return Ok(None) }
        tx.commit()?;
        Ok(Some(FactorAssurance { account, epoch, verified_at: now }))
    }

    pub(crate) fn create_login_challenge(&self, account: NonZeroU64, epoch: u64,
                                         digest: [u8; 32], now: i64) -> Result<bool, StoreError> {
        let Some(expires) = now.checked_add(90).filter(|_| now >= 0) else { return Ok(false) };
        Ok(self.db.execute(
            "INSERT INTO mfa_login_challenge_v1(digest,account,epoch,expires)
             SELECT ?1,account,epoch,?4 FROM mfa_factor_v1 WHERE account=?2 AND epoch=?3
             ON CONFLICT(digest) DO NOTHING",
            params![digest, account.get().to_be_bytes(), epoch.to_be_bytes(), expires],
        )? == 1)
    }

    /// Reserve before verifying even a malformed or wrong code. It cannot be retried.
    /// Account/IP rate limiting and cleanup are separate release gates.
    pub(crate) fn reserve_login_attempt(&self, account: NonZeroU64, epoch: u64,
                                        digest: [u8; 32], now: i64) -> Result<Option<LoginAttempt>, StoreError> {
        if now < 0 { return Ok(None) }
        let updated = self.db.execute(
            "UPDATE mfa_login_challenge_v1 SET state=1
             WHERE digest=?1 AND account=?2 AND epoch=?3 AND expires>?4 AND state=0
             AND EXISTS(SELECT 1 FROM mfa_factor_v1 WHERE account=?2 AND epoch=?3)",
            params![digest, account.get().to_be_bytes(), epoch.to_be_bytes(), now],
        )?;
        Ok((updated == 1).then_some(LoginAttempt { account, epoch, digest }))
    }

    /// Call only with a step obtained from cryptographic verification and
    /// mint no session unless this transaction commits successfully.
    fn commit_verified_step(&mut self, attempt: LoginAttempt, step: u64, now: i64) -> Result<bool, StoreError> {
        if now < 0 { return Ok(false) }
        let step = i64::try_from(step).map_err(|_| StoreError::Database)?;
        let account = attempt.account.get().to_be_bytes();
        let epoch = attempt.epoch.to_be_bytes();
        let tx = self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE mfa_login_challenge_v1 SET state=2
             WHERE digest=?1 AND account=?2 AND epoch=?3 AND expires>?4 AND state=1",
            params![attempt.digest, account, epoch, now],
        )?;
        if changed != 1 { return Ok(false) }
        let changed = tx.execute(
            "UPDATE mfa_factor_v1 SET last_step=?3
             WHERE account=?1 AND epoch=?2 AND (last_step IS NULL OR last_step<?3)",
            params![account, epoch, step],
        )?;
        if changed != 1 { return Ok(false) }
        tx.commit()?;
        Ok(true)
    }
    pub(crate) fn connection(&self) -> &Connection {
        &self.db
    }

    pub(crate) fn open(db: Connection, key: &[u8; 32]) -> Result<Self, StoreError> {
        let key = aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| StoreError::Crypto)?,
        );
        db.execute_batch("CREATE TABLE IF NOT EXISTS mfa_factor_v1 (
            account BLOB PRIMARY KEY NOT NULL, epoch BLOB NOT NULL,
            nonce BLOB NOT NULL CHECK(length(nonce)=12), sealed BLOB NOT NULL
            CHECK(length(sealed)=36), last_step INTEGER CHECK(last_step>=0)) STRICT;
            CREATE TABLE IF NOT EXISTS mfa_login_challenge_v1 (
                digest BLOB PRIMARY KEY NOT NULL CHECK(length(digest)=32),
                account BLOB NOT NULL, epoch BLOB NOT NULL, expires INTEGER NOT NULL,
                state INTEGER NOT NULL DEFAULT 0 CHECK(state BETWEEN 0 AND 2)) STRICT;
            CREATE TABLE IF NOT EXISTS mfa_staging_session_v1 (
                digest BLOB PRIMARY KEY NOT NULL CHECK(length(digest)=32),
                account BLOB NOT NULL, epoch BLOB NOT NULL, expires INTEGER NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS mfa_enrollment_v1 (
                account BLOB PRIMARY KEY NOT NULL, epoch BLOB NOT NULL,
                nonce BLOB NOT NULL CHECK(length(nonce)=12), sealed BLOB NOT NULL
                CHECK(length(sealed)=36), expires INTEGER NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS mfa_recovery_v1 (
                account BLOB NOT NULL, epoch BLOB NOT NULL,
                salt BLOB NOT NULL CHECK(length(salt)=16), digest BLOB NOT NULL CHECK(length(digest)=32),
                used INTEGER NOT NULL DEFAULT 0 CHECK(used IN (0,1)), PRIMARY KEY(account,epoch)) STRICT;
            CREATE TABLE IF NOT EXISTS mfa_refresh_v1 (
                digest BLOB PRIMARY KEY NOT NULL CHECK(length(digest)=32),
                account BLOB NOT NULL, epoch BLOB NOT NULL, expires INTEGER NOT NULL) STRICT;")?;
        Ok(Self { db, key })
    }

    // Call only after fresh primary authentication and verified enrollment.
    // Conflict is a hard rejection; rotation needs a separate revocation design.
    pub(crate) fn insert(&self, account: NonZeroU64, epoch: u64, seed: &[u8; 20],
                         enrolled_step: u64) -> Result<bool, StoreError> {
        let mut nonce = [0u8; 12];
        SystemRandom::new().fill(&mut nonce).map_err(|_| StoreError::Crypto)?;
        let mut sealed = seed.to_vec();
        self.key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(binding(account, epoch)),
            &mut sealed,
        ).map_err(|_| StoreError::Crypto)?;
        Ok(self.db.execute(
            "INSERT INTO mfa_factor_v1(account,epoch,nonce,sealed,last_step)
             VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account) DO NOTHING",
            params![account.get().to_be_bytes(), epoch.to_be_bytes(), nonce, sealed,
                    i64::try_from(enrolled_step).map_err(|_| StoreError::Database)?],
        )? == 1)
    }

    pub(crate) fn load(&self, account: NonZeroU64, epoch: u64) -> Result<Option<[u8; 20]>, StoreError> {
        let row = self.db.query_row(
            "SELECT nonce,sealed FROM mfa_factor_v1 WHERE account=?1 AND epoch=?2",
            params![account.get().to_be_bytes(), epoch.to_be_bytes()],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
        ).optional()?;
        let Some((nonce, mut sealed)) = row else { return Ok(None); };
        let nonce = aead::Nonce::try_assume_unique_for_key(&nonce).map_err(|_| StoreError::Crypto)?;
        let plain = self.key.open_in_place(nonce, aead::Aad::from(binding(account, epoch)), &mut sealed)
            .map_err(|_| StoreError::Crypto)?;
        Ok(Some(plain.try_into().map_err(|_| StoreError::Crypto)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mfa_refresh_rotates_once_with_current_epoch_and_fixed_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("refresh.sqlite");
        let open = || FactorStore::open(Connection::open(&path).unwrap(), &[0x55;32]).unwrap();
        let id = NonZeroU64::new(9).unwrap();
        let mut s = open();
        assert!(s.insert(id,8,b"12345678901234567890",0).unwrap());
        assert!(s.rotate_mfa_refresh("ordinary-token",59).unwrap().is_none());
        assert!(s.create_login_challenge(id,8,[1;32],59).unwrap());
        let proof = s.verify_login(id,8,[1;32],b"287082",59).unwrap().unwrap();
        let token = s.issue_mfa_refresh(id,proof,59).unwrap().unwrap();
        assert!(!std::fs::read(&path).unwrap().windows(token.len()).any(|w|w==token.as_bytes()));
        drop(s);
        let mut s = open();
        let mut wrong_key = FactorStore::open(Connection::open(&path).unwrap(), &[0x56;32]).unwrap();
        assert!(matches!(wrong_key.rotate_mfa_refresh(&token,60), Err(StoreError::Crypto)));
        drop(wrong_key);
        let (next,who,epoch) = s.rotate_mfa_refresh(&token,60).unwrap().unwrap();
        assert_eq!((who,epoch),(id,8));
        assert_ne!(next,token);
        assert!(open().rotate_mfa_refresh(&token,60).unwrap().is_none());
        assert!(s.rotate_mfa_refresh(&next,59+MFA_REFRESH_LIFETIME).unwrap().is_none());
        s.db.execute("UPDATE mfa_factor_v1 SET epoch=?1",params![9u64.to_be_bytes()]).unwrap();
        assert!(open().rotate_mfa_refresh(&next,61).unwrap().is_none());
    }
    #[test]
    fn recovery_is_one_use_across_restart_and_burns_wrong_challenge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("isolated-recovery.sqlite");
        let open = || FactorStore::open(Connection::open(&path).unwrap(), &[0x55;32]).unwrap();
        let id = NonZeroU64::new(9).unwrap();
        let other = NonZeroU64::new(10).unwrap();
        let mut store = open();
        let seed = *b"12345678901234567890";
        assert!(store.insert(id, 8, &seed, 0).unwrap());
        assert!(store.insert(other, 8, &seed, 0).unwrap());
        assert!(store.create_login_challenge(id, 8, [1;32], 59).unwrap());
        let proof = store.verify_login(id, 8, [1;32], b"287082", 59).unwrap().unwrap();
        let code = store.issue_recovery_code(id, 8, proof, 59).unwrap().unwrap();
        assert_eq!(code.len(), 32);
        assert!(!std::fs::read(&path).unwrap().windows(code.len()).any(|w| w == code.as_bytes()));
        assert!(store.create_login_challenge(id, 8, [2;32], 60).unwrap());
        assert!(store.verify_recovery(other, 8, [2;32], code.as_bytes(), 60).unwrap().is_none());
        assert!(store.verify_recovery(id, 7, [2;32], code.as_bytes(), 60).unwrap().is_none());
        assert!(store.verify_recovery(id, 8, [2;32], b"wrong", 60).unwrap().is_none());
        assert!(store.verify_recovery(id, 8, [2;32], code.as_bytes(), 60).unwrap().is_none());
        assert!(store.create_login_challenge(id, 8, [3;32], 60).unwrap());
        let assurance = store.verify_recovery(id, 8, [3;32], code.as_bytes(), 60).unwrap().unwrap();
        assert!(store.authorize_staging_issuance(id, 8, assurance, 60).unwrap());
        drop(store);
        let mut store = open();
        assert!(store.create_login_challenge(id, 8, [4;32], 60).unwrap());
        assert!(store.verify_recovery(id, 8, [4;32], code.as_bytes(), 60).unwrap().is_none());
    }
    #[test]
    fn enrollment_remains_inert_until_confirm_and_cannot_replace_factor() {
        let id = NonZeroU64::new(9).unwrap();
        let mut store = FactorStore::open(Connection::open_in_memory().unwrap(), &[0x41;32]).unwrap();
        let pending = store.begin_enrollment(id, 3, 60).unwrap().unwrap();
        assert!(!store.create_login_challenge(id, 3, [1;32], 60).unwrap());
        assert!(store.begin_enrollment(id, 3, 60).unwrap().is_none());
        assert!(store.cancel_enrollment(id, 3).unwrap());
        assert!(!store.finish_enrollment(id, 3, &totp_text(&pending, 2), 60).unwrap());
        assert!(store.begin_enrollment(id, 3, 60).unwrap().is_some());
        assert!(!store.finish_enrollment(id, 3, b"wrong", 60).unwrap());
        let fresh = store.begin_enrollment(id, 3, 60).unwrap().unwrap();
        assert!(!store.finish_enrollment(id, 4, &totp_text(&fresh, 2), 60).unwrap());
        assert!(store.finish_enrollment(id, 3, &totp_text(&fresh, 2), 60).unwrap());
        assert!(store.begin_enrollment(id, 3, 61).unwrap().is_none());
        assert!(store.create_login_challenge(id, 3, [2;32], 61).unwrap());
        assert!(store.verify_login(id, 3, [2;32], &totp_text(&fresh, 2), 61).unwrap().is_none());
    }
    #[test]
    fn only_fresh_current_account_assurance_reaches_staging_issuer() {
        let acct = NonZeroU64::new(9).unwrap();
        let other = NonZeroU64::new(10).unwrap();
        let epoch = 3;
        let seed = *b"12345678901234567890";
        assert_eq!(&totp_text(&seed, 1), b"287082"); // RFC 6238 SHA-1 vector, last six.
        let mut store = FactorStore::open(Connection::open_in_memory().unwrap(), &[0x41;32]).unwrap();
        assert!(store.insert(acct, epoch, &seed, 1).unwrap());
        for n in 1..=4 { assert!(store.create_login_challenge(acct, epoch, [n;32], 90).unwrap()); }
        assert!(store.verify_login(acct, epoch, [1;32], b"wrong", 90).unwrap().is_none());
        let code = totp_text(&seed, 3);
        assert!(store.verify_login(acct, epoch, [1;32], &code, 90).unwrap().is_none());
        let first = store.verify_login(acct, epoch, [2;32], &code, 90).unwrap().unwrap();
        assert!(!store.authorize_staging_issuance(other, epoch, first, 90).unwrap());
        assert!(store.verify_login(acct, epoch, [3;32], &code, 90).unwrap().is_none());
        let fresh = store.verify_login(acct, epoch, [4;32], &totp_text(&seed, 4), 120).unwrap().unwrap();
        assert!(store.authorize_staging_issuance(acct, epoch, fresh, 120).unwrap());
        assert!(store.create_login_challenge(acct, epoch, [5;32], 120).unwrap());
        let prior = store.verify_login(acct, epoch, [5;32], &totp_text(&seed, 5), 150).unwrap().unwrap();
        store.db.execute("UPDATE mfa_factor_v1 SET epoch=?1", params![4u64.to_be_bytes()]).unwrap();
        assert!(!store.authorize_staging_issuance(acct, epoch, prior, 150).unwrap());
    }

    #[test]
    fn login_attempt_is_one_use_epoch_bound_and_step_commit_is_durable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth-fixture.sqlite");
        let id = NonZeroU64::new(4).unwrap();
        let open = || FactorStore::open(Connection::open(&path).unwrap(), &[0x11;32]).unwrap();
        let mut store = open();
        assert!(store.insert(id, 7, &[0x71;20], 100).unwrap());
        assert!(!store.create_login_challenge(id, 8, [1;32], 3000).unwrap());
        for n in 1..=5 { assert!(store.create_login_challenge(id, 7, [n;32], 3000).unwrap()); }
        assert!(store.reserve_login_attempt(id, 7, [1;32], 3090).unwrap().is_none());
        assert!(store.reserve_login_attempt(id, 8, [2;32], 3001).unwrap().is_none());
        let verified = store.reserve_login_attempt(id, 7, [2;32], 3001).unwrap().unwrap();
        assert!(open().reserve_login_attempt(id, 7, [2;32], 3001).unwrap().is_none());
        assert!(store.commit_verified_step(verified, 101, 3031).unwrap());
        drop(store);
        let mut store = open();
        let replay = store.reserve_login_attempt(id, 7, [3;32], 3031).unwrap().unwrap();
        assert!(!store.commit_verified_step(replay, 101, 3031).unwrap());
        let expired = store.reserve_login_attempt(id, 7, [4;32], 3031).unwrap().unwrap();
        assert!(!store.commit_verified_step(expired, 102, 3090).unwrap());
        let current = store.reserve_login_attempt(id, 7, [5;32], 3031).unwrap().unwrap();
        store.db.execute("UPDATE mfa_factor_v1 SET epoch=?1", params![8u64.to_be_bytes()]).unwrap();
        assert!(!store.commit_verified_step(current, 102, 3061).unwrap());
    }

    #[test]
    fn encrypted_factor_reopens_and_refuses_wrong_key_or_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("isolated.sqlite");
        let account = NonZeroU64::new(211).unwrap();
        let seed = [0x71;20];
        let open = |key: &[u8; 32]| FactorStore::open(Connection::open(&path).unwrap(), key).unwrap();
        let store = open(&[0x11;32]);
        assert!(store.insert(account, 3, &seed, 12).unwrap());
        assert!(!store.insert(account, 4, &seed, 13).unwrap());
        assert!(!std::fs::read(&path).unwrap().windows(seed.len()).any(|w| w == seed));
        drop(store);
        let store = open(&[0x11;32]);
        assert!(store.load(account, 3).unwrap().is_some_and(|loaded| loaded == seed));
        assert!(store.load(account, 4).unwrap().is_none());
        let wrong = open(&[0x22;32]);
        assert!(matches!(wrong.load(account, 3), Err(StoreError::Crypto)));
        let different_account = NonZeroU64::new(212).unwrap();
        store.db.execute("UPDATE mfa_factor_v1 SET account=?1", params![different_account.get().to_be_bytes()]).unwrap();
        assert!(matches!(store.load(different_account, 3), Err(StoreError::Crypto)));
    }
}
