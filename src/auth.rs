//! Bedrock login authentication and transport encryption.
//!
//! Verifies the login identity evidence (legacy 1/3-token Mojang chain,
//! modern self-signed token, or a modern full token against configured
//! trusted issuers) down to a trusted root public key, enforces ES384
//! only, validates expiry/not-before windows with bounded clock skew, binds
//! the client-data JWT to the chain/cpk client key, and derives identity
//! (XUID, UUID, name) exclusively from verified claims.
//!
//! Also owns the ServerToClientHandshake JWT/ECDH key derivation and the
//! AES-256-CTR ("fake GCM") packet cipher + checksum used after the
//! handshake. `online-mode=true` remains fail-closed in the server/config
//! paths; offline mode keeps its existing unverified parse path untouched.

use crate::auth_crypto::{
    ecdsa_verify_sha384, os_random, uuid_from_xuid, AesCtr, PrivateKey, PublicKey,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub use crate::auth_crypto::uuid_from_xuid as xuid_uuid;

pub const CLOCK_DRIFT_MAX: u64 = 60;
pub const MOJANG_AUDIENCE: &str = "api://auth-minecraft-services/multiplayer";
pub const MOJANG_ISSUER: &str = "Mojang";
pub const MOJANG_ROOT_KEY_DER_B64: &str = "MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAECRXueJeTDqNRRgJi/vlRufByu/2G0i2Ebt6YMar5QX/R0DIIyrJMcUpruK4QveTfJSTp3Shlq4Gk34cD/4GUWwkv0DVuzeuB+tXija7HBxii03NHDbPAD0AKnLr2wdAp";

pub const AUTH_TYPE_FULL: i64 = 0;
pub const AUTH_TYPE_GUEST: i64 = 1;
pub const AUTH_TYPE_SELF_SIGNED: i64 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    MissingCredentials,
    Malformed,
    UnsupportedAlgorithm,
    UnsupportedAuthType,
    GuestUnsupported,
    BadSignature,
    Expired,
    NotYetValid,
    WrongIssuer,
    WrongAudience,
    UntrustedKey,
    AuthenticationRequired,
    InvalidIdentity,
    InvalidUsername,
    InvalidUuid,
    InvalidXuid,
    InvalidClientKey,
    InvalidClientData,
    Checksum,
    CryptoUnavailable,
}

impl AuthError {
    pub fn code(&self) -> &'static str {
        match self {
            AuthError::MissingCredentials => "missing_credentials",
            AuthError::Malformed => "malformed",
            AuthError::UnsupportedAlgorithm => "unsupported_algorithm",
            AuthError::UnsupportedAuthType => "unsupported_auth_type",
            AuthError::GuestUnsupported => "guest_unsupported",
            AuthError::BadSignature => "bad_signature",
            AuthError::Expired => "expired",
            AuthError::NotYetValid => "not_yet_valid",
            AuthError::WrongIssuer => "wrong_issuer",
            AuthError::WrongAudience => "wrong_audience",
            AuthError::UntrustedKey => "untrusted_key",
            AuthError::AuthenticationRequired => "authentication_required",
            AuthError::InvalidIdentity => "invalid_identity",
            AuthError::InvalidUsername => "invalid_username",
            AuthError::InvalidUuid => "invalid_uuid",
            AuthError::InvalidXuid => "invalid_xuid",
            AuthError::InvalidClientKey => "invalid_client_key",
            AuthError::InvalidClientData => "invalid_client_data",
            AuthError::Checksum => "checksum",
            AuthError::CryptoUnavailable => "crypto_unavailable",
        }
    }
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for AuthError {}

// ---------------------------------------------------------------------------
// Base64 helpers
// ---------------------------------------------------------------------------

pub fn base64_std_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    let mut chunks = data.chunks_exact(3);
    for chunk in &mut chunks {
        let v = ((chunk[0] as u32) << 16)
            | ((chunk[1] as u32) << 8)
            | chunk[2] as u32;
        out.push(TABLE[((v >> 18) & 63) as usize] as char);
        out.push(TABLE[((v >> 12) & 63) as usize] as char);
        out.push(TABLE[((v >> 6) & 63) as usize] as char);
        out.push(TABLE[(v & 63) as usize] as char);
    }
    let rem = chunks.remainder();
    match rem.len() {
        1 => {
            let v = (rem[0] as u32) << 16;
            out.push(TABLE[((v >> 18) & 63) as usize] as char);
            out.push(TABLE[((v >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let v = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
            out.push(TABLE[((v >> 18) & 63) as usize] as char);
            out.push(TABLE[((v >> 12) & 63) as usize] as char);
            out.push(TABLE[((v >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

pub fn base64url_encode(data: &[u8]) -> String {
    let mut s = base64_std_encode(data);
    s = s.replace('+', "-").replace('/', "_");
    while s.ends_with('=') {
        s.pop();
    }
    s
}

/// Strict-ish base64 decoder accepting standard and URL-safe alphabets and
/// optional padding. Rejects unknown characters, bad length and non-zero
/// trailing bits; never panics on hostile input.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() > 16 * 1024 * 1024 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    let mut pad = 0usize;
    while end > 0 && bytes[end - 1] == b'=' {
        end -= 1;
        pad += 1;
        if pad > 2 {
            return None;
        }
    }
    if pad > 0 && bytes[..end].contains(&b'=') {
        return None;
    }
    if pad > 0 && bytes.len() % 4 != 0 {
        return None;
    }
    let rem = end % 4;
    if rem == 1 {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(end / 4 * 3 + 3);
    let mut i = 0usize;
    while i + 4 <= end {
        let a = val(bytes[i])?;
        let b = val(bytes[i + 1])?;
        let c = val(bytes[i + 2])?;
        let d = val(bytes[i + 3])?;
        let v = (a << 18) | (b << 12) | (c << 6) | d;
        out.push((v >> 16) as u8);
        out.push((v >> 8) as u8);
        out.push(v as u8);
        i += 4;
    }
    match rem {
        2 => {
            let a = val(bytes[i])?;
            let b = val(bytes[i + 1])?;
            if b & 0x0f != 0 {
                return None;
            }
            out.push(((a << 2) | (b >> 4)) as u8);
        }
        3 => {
            let a = val(bytes[i])?;
            let b = val(bytes[i + 1])?;
            let c = val(bytes[i + 2])?;
            if c & 0x03 != 0 {
                return None;
            }
            let v = (a << 18) | (b << 12) | (c << 6);
            out.push((v >> 16) as u8);
            out.push((v >> 8) as u8);
        }
        0 => {}
        _ => return None,
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// JWT parsing/signing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ParsedJwt {
    pub header: Value,
    pub payload: Value,
    pub signature: Vec<u8>,
    pub signed_input: String,
}

pub fn parse_jwt(token: &str) -> Result<ParsedJwt, AuthError> {
    if token.is_empty() || token.len() > 8 * 1024 * 1024 {
        return Err(AuthError::Malformed);
    }
    let mut parts = token.split('.');
    let h = parts.next().ok_or(AuthError::Malformed)?;
    let p = parts.next().ok_or(AuthError::Malformed)?;
    let s = parts.next().ok_or(AuthError::Malformed)?;
    if parts.next().is_some() || h.is_empty() || p.is_empty() || s.is_empty() {
        return Err(AuthError::Malformed);
    }
    let hb = base64_decode(h).ok_or(AuthError::Malformed)?;
    let pb = base64_decode(p).ok_or(AuthError::Malformed)?;
    let sb = base64_decode(s).ok_or(AuthError::Malformed)?;
    let header: Value =
        serde_json::from_slice(&hb).map_err(|_| AuthError::Malformed)?;
    let payload: Value =
        serde_json::from_slice(&pb).map_err(|_| AuthError::Malformed)?;
    if !header.is_object() || !payload.is_object() {
        return Err(AuthError::Malformed);
    }
    Ok(ParsedJwt {
        header,
        payload,
        signature: sb,
        signed_input: format!("{h}.{p}"),
    })
}

pub fn sign_jwt_es384(
    header: &Value,
    payload: &Value,
    key: &PrivateKey,
) -> Option<String> {
    if !header.is_object() || !payload.is_object() {
        return None;
    }
    let h = serde_json::to_vec(header).ok()?;
    let p = serde_json::to_vec(payload).ok()?;
    let h_b64 = base64url_encode(&h);
    let p_b64 = base64url_encode(&p);
    let signed = format!("{h_b64}.{p_b64}");
    let sig = key.sign_sha384(signed.as_bytes())?;
    Some(format!("{signed}.{}", base64url_encode(&sig)))
}

fn header_alg_es384(parsed: &ParsedJwt) -> Result<(), AuthError> {
    match parsed.header.get("alg").and_then(Value::as_str) {
        Some("ES384") => Ok(()),
        Some(_) => Err(AuthError::UnsupportedAlgorithm),
        None => Err(AuthError::Malformed),
    }
}

fn verify_jwt_sig(parsed: &ParsedJwt, key: &PublicKey) -> Result<(), AuthError> {
    if parsed.signature.len() != 96 {
        return Err(AuthError::BadSignature);
    }
    let mut sig = [0u8; 96];
    sig.copy_from_slice(&parsed.signature);
    if ecdsa_verify_sha384(key, parsed.signed_input.as_bytes(), &sig) {
        Ok(())
    } else {
        Err(AuthError::BadSignature)
    }
}

fn check_time(
    claims: &Value,
    now: u64,
    skew: u64,
    require_exp: bool,
) -> Result<(), AuthError> {
    let now_i = now as i128;
    let skew_i = skew as i128;
    match claims.get("exp") {
        Some(v) => {
            let exp = v.as_u64().ok_or(AuthError::Malformed)? as i128;
            if now_i > exp + skew_i {
                return Err(AuthError::Expired);
            }
        }
        None if require_exp => return Err(AuthError::Malformed),
        None => {}
    }
    if let Some(v) = claims.get("nbf") {
        let nbf = v.as_u64().ok_or(AuthError::Malformed)? as i128;
        if nbf > now_i + skew_i {
            return Err(AuthError::NotYetValid);
        }
    }
    Ok(())
}

fn check_issuer(claims: &Value, expected: &str) -> Result<(), AuthError> {
    match claims.get("iss").and_then(Value::as_str) {
        Some(iss) if iss == expected => Ok(()),
        _ => Err(AuthError::WrongIssuer),
    }
}

fn check_audience(claims: &Value, expected: &str) -> Result<(), AuthError> {
    let ok = match claims.get("aud") {
        Some(Value::String(s)) => s == expected,
        Some(Value::Array(items)) => {
            items.iter().any(|v| v.as_str() == Some(expected))
        }
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(AuthError::WrongAudience)
    }
}

fn claim_string_or_number(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn key_from_der_bytes(der: &[u8]) -> Result<PublicKey, AuthError> {
    if der.is_empty() || der.len() > 1024 {
        return Err(AuthError::InvalidClientKey);
    }
    PublicKey::parse_spki_der(der).ok_or(AuthError::InvalidClientKey)
}

fn key_from_base64_der(text: &str) -> Result<(PublicKey, Vec<u8>), AuthError> {
    let der = base64_decode(text).ok_or(AuthError::InvalidClientKey)?;
    let key = key_from_der_bytes(&der)?;
    Ok((key, der))
}

fn identity_public_key_claim(
    claims: &Value,
) -> Result<Option<PublicKey>, AuthError> {
    match claims.get("identityPublicKey") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let (key, _) = key_from_base64_der(s)?;
            Ok(Some(key))
        }
        Some(_) => Err(AuthError::InvalidClientKey),
    }
}

fn validate_xuid(raw: &str) -> Result<String, AuthError> {
    if raw.is_empty()
        || raw.len() > 19
        || !raw.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(AuthError::InvalidXuid);
    }
    let value: i64 = raw.parse().map_err(|_| AuthError::InvalidXuid)?;
    if value <= 0 {
        return Err(AuthError::InvalidXuid);
    }
    Ok(value.to_string())
}

fn validate_username(name: &str, authenticated: bool) -> Result<(), AuthError> {
    let max = if authenticated { 15 } else { 16 };
    if name.is_empty()
        || name.len() > max
        || name.starts_with(' ')
        || name.ends_with(' ')
        || name.contains("  ")
        || name.chars().any(|c| c.is_control())
    {
        return Err(AuthError::InvalidUsername);
    }
    if name.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return Err(AuthError::InvalidUsername);
    }
    if authenticated {
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b' ')
        {
            return Err(AuthError::InvalidUsername);
        }
    } else if !name
        .chars()
        .all(|c| c.is_alphanumeric() || c == ' ')
        || name.chars().all(|c| c == ' ')
    {
        return Err(AuthError::InvalidUsername);
    }
    Ok(())
}

fn uuid_shape_ok(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    match bytes.len() {
        32 => bytes.iter().all(u8::is_ascii_hexdigit),
        36 => {
            let hyphens = [8usize, 13, 18, 23];
            bytes.iter().enumerate().all(|(i, b)| {
                if hyphens.contains(&i) {
                    *b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
        }
        _ => false,
    }
}

fn parse_uuid_claim(raw: &str) -> Result<[u8; 16], AuthError> {
    if !uuid_shape_ok(raw) {
        return Err(AuthError::InvalidUuid);
    }
    let uuid = crate::packets::parse_uuid_str(raw).ok_or(AuthError::InvalidUuid)?;
    if uuid == [0u8; 16] {
        return Err(AuthError::InvalidUuid);
    }
    Ok(uuid)
}

// -- ClientData validation (mirrors gophertunnel ClientData.Validate) --------

fn cd_int(v: &Value, key: &str) -> Result<Option<i64>, AuthError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => x
            .as_i64()
            .map(Some)
            .ok_or(AuthError::InvalidClientData),
    }
}

fn cd_str<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>, AuthError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        _ => Err(AuthError::InvalidClientData),
    }
}

fn cd_str_any<'a>(
    v: &'a Value,
    keys: &[&str],
) -> Result<Option<&'a str>, AuthError> {
    for key in keys {
        if v.get(*key).is_some() {
            return cd_str(v, key);
        }
    }
    Ok(None)
}

fn validate_bcp47_language(code: &str) -> bool {
    if code.is_empty() || code.len() > 35 {
        return false;
    }
    let normalized = code.replace('_', "-");
    let mut parts = normalized.split('-');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.len() < 2 || first.len() > 8 || !first.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return false;
    }
    for part in parts {
        if part.is_empty()
            || part.len() > 8
            || !part.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return false;
        }
    }
    true
}

fn validate_platform_uuid(raw: &str) -> bool {
    raw.is_empty()
        || (uuid_shape_ok(raw) && crate::packets::parse_uuid_str(raw).is_some())
}

fn validate_server_address(addr: &str) -> bool {
    if addr.is_empty() || addr.len() > 512 || addr.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some((scheme, _)) = addr.split_once("://") {
        if !scheme.eq_ignore_ascii_case("http")
            && !scheme.eq_ignore_ascii_case("https")
        {
            return false;
        }
    }
    let parse_host_port = |authority: &str| -> bool {
        let Some((host, port)) = authority.rsplit_once(':') else {
            return false;
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return false;
        }
        match port.parse::<u16>() {
            Ok(p) if p > 0 => true,
            _ => false,
        }
    };
    if let Some(rest) = addr
        .strip_prefix("https://")
        .or_else(|| addr.strip_prefix("http://"))
    {
        let authority = rest.split('/').next().unwrap_or("");
        if parse_host_port(authority) {
            return true;
        }
        // Newer clients may append the port twice:
        // `https://host:port:port`.
        if let Some((prefix, last)) = authority.rsplit_once(':') {
            if let Some((_, prev)) = prefix.rsplit_once(':') {
                if prev == last && last.parse::<u16>().is_ok() && parse_host_port(prefix) {
                    return true;
                }
            }
        }
        false
    } else {
        parse_host_port(addr)
    }
}

fn validate_image_data(
    encoded: &str,
    width: Option<i64>,
    height: Option<i64>,
) -> Result<(), AuthError> {
    let bytes = base64_decode(encoded).ok_or(AuthError::InvalidClientData)?;
    let w = width.unwrap_or(0);
    let h = height.unwrap_or(0);
    if w < 0 || h < 0 {
        return Err(AuthError::InvalidClientData);
    }
    let expected = w
        .checked_mul(h)
        .and_then(|v| v.checked_mul(4))
        .ok_or(AuthError::InvalidClientData)?;
    if i64::try_from(bytes.len()).ok() != Some(expected) {
        return Err(AuthError::InvalidClientData);
    }
    Ok(())
}

fn validate_client_data_claims(claims: &Value) -> Result<(), AuthError> {
    let device_os = cd_int(claims, "DeviceOS")?.ok_or(AuthError::InvalidClientData)?;
    if !(1..=15).contains(&device_os) {
        return Err(AuthError::InvalidClientData);
    }
    let game_version =
        cd_str(claims, "GameVersion")?.ok_or(AuthError::InvalidClientData)?;
    if game_version.is_empty()
        || game_version.len() > 32
        || !game_version.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || !game_version.bytes().any(|b| b.is_ascii_digit())
    {
        return Err(AuthError::InvalidClientData);
    }
    let language =
        cd_str(claims, "LanguageCode")?.ok_or(AuthError::InvalidClientData)?;
    if !validate_bcp47_language(language) {
        return Err(AuthError::InvalidClientData);
    }
    if let Some(id) = cd_str_any(claims, &["PlatformOfflineId", "PlatformOfflineID"])? {
        if !validate_platform_uuid(id) {
            return Err(AuthError::InvalidClientData);
        }
    }
    if let Some(id) = cd_str_any(claims, &["PlatformOnlineId", "PlatformOnlineID"])? {
        if !id.is_empty()
            && (id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) || id.parse::<u64>().is_err())
        {
            return Err(AuthError::InvalidClientData);
        }
    }
    if let Some(id) = cd_str_any(claims, &["SelfSignedId", "SelfSignedID"])? {
        if !id.is_empty() && !validate_platform_uuid(id) {
            return Err(AuthError::InvalidClientData);
        }
    }
    let server_addr =
        cd_str(claims, "ServerAddress")?.ok_or(AuthError::InvalidClientData)?;
    if !validate_server_address(server_addr) {
        return Err(AuthError::InvalidClientData);
    }
    validate_image_data(
        cd_str(claims, "SkinData")?.unwrap_or(""),
        cd_int(claims, "SkinImageWidth")?,
        cd_int(claims, "SkinImageHeight")?,
    )?;
    validate_image_data(
        cd_str(claims, "CapeData")?.unwrap_or(""),
        cd_int(claims, "CapeImageWidth")?,
        cd_int(claims, "CapeImageHeight")?,
    )?;
    if let Some(playfab) =
        cd_str_any(claims, &["PlayFabId", "PlayFabID"])?
    {
        if !playfab
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(AuthError::InvalidClientData);
        }
    }
    if let Some(anims) = claims.get("AnimatedImageData") {
        if !anims.is_null() {
            let list = anims.as_array().ok_or(AuthError::InvalidClientData)?;
            if list.len() > 16 {
                return Err(AuthError::InvalidClientData);
            }
            for anim in list {
                if !anim.is_object() {
                    return Err(AuthError::InvalidClientData);
                }
                validate_image_data(
                    cd_str(anim, "Image")?.unwrap_or(""),
                    cd_int(anim, "ImageWidth")?,
                    cd_int(anim, "ImageHeight")?,
                )?;
                let kind = cd_int(anim, "Type")?.unwrap_or(0);
                if !(0..=3).contains(&kind) {
                    return Err(AuthError::InvalidClientData);
                }
            }
        }
    }
    let geometry = cd_str_any(claims, &["SkinGeometryData", "SkinGeometry"])?
        .unwrap_or("");
    if !geometry.is_empty() {
        let raw = base64_decode(geometry).ok_or(AuthError::InvalidClientData)?;
        let parsed: Value =
            serde_json::from_slice(&raw).map_err(|_| AuthError::InvalidClientData)?;
        if !parsed.is_object() {
            return Err(AuthError::InvalidClientData);
        }
    }
    let patch =
        cd_str(claims, "SkinResourcePatch")?.ok_or(AuthError::InvalidClientData)?;
    let patch_raw = base64_decode(patch).ok_or(AuthError::InvalidClientData)?;
    let patch_json: Value =
        serde_json::from_slice(&patch_raw).map_err(|_| AuthError::InvalidClientData)?;
    if !patch_json.is_object() {
        return Err(AuthError::InvalidClientData);
    }
    let skin_id = cd_str(claims, "SkinId")?.ok_or(AuthError::InvalidClientData)?;
    if skin_id.is_empty() || skin_id.len() > 1024 {
        return Err(AuthError::InvalidClientData);
    }
    if let Some(ui) = cd_int(claims, "UIProfile")? {
        if !(0..=2).contains(&ui) {
            return Err(AuthError::InvalidClientData);
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct TrustedIssuer {
    pub issuer: String,
    pub key_id: Option<String>,
    pub key: PublicKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub xuid: Option<String>,
    pub username: String,
    pub uuid: [u8; 16],
    pub authenticated: bool,
    pub client_key: PublicKey,
    pub client_key_der: Vec<u8>,
    pub playfab_id: Option<String>,
    pub title_id: Option<String>,
    pub method: &'static str,
}

#[derive(Clone, Debug)]
pub struct AuthVerifier {
    pub root_key: PublicKey,
    pub trusted_issuers: Vec<TrustedIssuer>,
    pub clock_skew_secs: u64,
}

pub fn mojang_root_key() -> Option<PublicKey> {
    let der = base64_decode(MOJANG_ROOT_KEY_DER_B64)?;
    PublicKey::parse_spki_der(&der)
}

impl AuthVerifier {
    pub fn mojang() -> Option<Self> {
        Some(Self {
            root_key: mojang_root_key()?,
            trusted_issuers: Vec::new(),
            clock_skew_secs: CLOCK_DRIFT_MAX,
        })
    }

    pub fn with_root_key(root_key: PublicKey) -> Self {
        Self {
            root_key,
            trusted_issuers: Vec::new(),
            clock_skew_secs: CLOCK_DRIFT_MAX,
        }
    }

    pub fn with_trusted_issuer(mut self, issuer: TrustedIssuer) -> Self {
        self.trusted_issuers.push(issuer);
        self
    }

    pub fn verify_login(
        &self,
        auth_type: Option<i64>,
        chain: &[String],
        token: Option<&str>,
        client_data_jwt: &str,
        now: u64,
        require_authenticated: bool,
    ) -> Result<VerifiedIdentity, AuthError> {
        if client_data_jwt.is_empty() {
            return Err(AuthError::InvalidClientData);
        }
        if auth_type == Some(AUTH_TYPE_GUEST) {
            return Err(AuthError::GuestUnsupported);
        }
        if let Some(tok) = token.filter(|t| !t.is_empty()) {
            if auth_type == Some(AUTH_TYPE_SELF_SIGNED) {
                let id = self.verify_modern_self_signed(tok, client_data_jwt, now)?;
                if require_authenticated {
                    return Err(AuthError::AuthenticationRequired);
                }
                return Ok(id);
            }
            if auth_type.is_none() || auth_type == Some(AUTH_TYPE_FULL) {
                let id = self.verify_modern_full(
                    tok,
                    client_data_jwt,
                    now,
                    require_authenticated,
                )?;
                return Ok(id);
            }
            return Err(AuthError::UnsupportedAuthType);
        }
        if !chain.is_empty() {
            if let Some(t) = auth_type {
                if t != AUTH_TYPE_FULL {
                    return Err(AuthError::UnsupportedAuthType);
                }
            }
            return self.verify_legacy_chain(
                chain,
                client_data_jwt,
                now,
                require_authenticated,
            );
        }
        Err(AuthError::MissingCredentials)
    }

    fn verify_client_data(
        &self,
        jwt: &str,
        key: &PublicKey,
        require_x5u_match: bool,
        now: u64,
    ) -> Result<ParsedJwt, AuthError> {
        let parsed = parse_jwt(jwt).map_err(|_| AuthError::InvalidClientData)?;
        header_alg_es384(&parsed).map_err(|_| AuthError::InvalidClientData)?;
        verify_jwt_sig(&parsed, key)?;
        if require_x5u_match {
            let x5u = parsed
                .header
                .get("x5u")
                .and_then(Value::as_str)
                .ok_or(AuthError::InvalidClientKey)?;
            let (header_key, header_der) = key_from_base64_der(x5u)?;
            if header_der != key.to_spki_der() || header_key != *key {
                return Err(AuthError::InvalidClientKey);
            }
        }
        if !parsed.payload.is_object() {
            return Err(AuthError::InvalidClientData);
        }
        match parsed.payload.get("exp") {
            Some(_) => check_time(&parsed.payload, now, self.clock_skew_secs, true)?,
            None => {}
        }
        match parsed.payload.get("nbf") {
            Some(_) => check_time(&parsed.payload, now, self.clock_skew_secs, false)?,
            None => {}
        }
        validate_client_data_claims(&parsed.payload)?;
        Ok(parsed)
    }

    fn verify_modern_self_signed(
        &self,
        token: &str,
        client_data_jwt: &str,
        now: u64,
    ) -> Result<VerifiedIdentity, AuthError> {
        let parsed = parse_jwt(token)?;
        header_alg_es384(&parsed)?;
        let claims = &parsed.payload;
        check_time(claims, now, self.clock_skew_secs, true)?;
        check_audience(claims, MOJANG_AUDIENCE)?;
        let cpk = claims
            .get("cpk")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidClientKey)?;
        let (client_key, client_der) = key_from_base64_der(cpk)?;
        verify_jwt_sig(&parsed, &client_key)?;
        // Self-signed token header x5u must also carry the same key.
        let x5u = parsed
            .header
            .get("x5u")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidClientKey)?;
        let (_, x5u_der) = key_from_base64_der(x5u)?;
        if x5u_der != client_der {
            return Err(AuthError::InvalidClientKey);
        }
        let username = claims
            .get("xname")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidIdentity)?
            .to_string();
        validate_username(&username, false)?;
        if claims.get("xid").and_then(claim_string_or_number).is_some_and(|x| !x.is_empty())
        {
            return Err(AuthError::InvalidIdentity);
        }
        let leg = claims
            .get("leguuid")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidUuid)?;
        let uuid = parse_uuid_claim(leg)?;
        let _client_data =
            self.verify_client_data(client_data_jwt, &client_key, true, now)?;
        Ok(VerifiedIdentity {
            xuid: None,
            username,
            uuid,
            authenticated: false,
            client_key,
            client_key_der: client_der,
            playfab_id: claims
                .get("mid")
                .and_then(Value::as_str)
                .map(str::to_string),
            title_id: claims
                .get("tid")
                .and_then(Value::as_str)
                .map(str::to_string),
            method: "self_signed",
        })
    }

    fn verify_modern_full(
        &self,
        token: &str,
        client_data_jwt: &str,
        now: u64,
        require_authenticated: bool,
    ) -> Result<VerifiedIdentity, AuthError> {
        let parsed = parse_jwt(token)?;
        header_alg_es384(&parsed)?;
        let claims = &parsed.payload;
        let iss = claims
            .get("iss")
            .and_then(Value::as_str)
            .ok_or(AuthError::WrongIssuer)?;
        let kid = parsed.header.get("kid").and_then(Value::as_str);
        let mut verified_with: Option<&TrustedIssuer> = None;
        for trusted in &self.trusted_issuers {
            if trusted.issuer != iss {
                continue;
            }
            if let Some(expected_kid) = &trusted.key_id {
                if kid != Some(expected_kid.as_str()) {
                    continue;
                }
            }
            if verify_jwt_sig(&parsed, &trusted.key).is_ok() {
                verified_with = Some(trusted);
                break;
            }
        }
        if verified_with.is_none() {
            return Err(AuthError::UntrustedKey);
        }
        check_time(claims, now, self.clock_skew_secs, true)?;
        check_audience(claims, MOJANG_AUDIENCE)?;
        let xid_raw = claims
            .get("xid")
            .and_then(claim_string_or_number)
            .ok_or(AuthError::InvalidXuid)?;
        if xid_raw.is_empty() {
            return Err(AuthError::InvalidXuid);
        }
        let xuid = validate_xuid(&xid_raw)?;
        let username = claims
            .get("xname")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidIdentity)?
            .to_string();
        validate_username(&username, true)?;
        let uuid = if let Some(leg) = claims.get("leguuid") {
            let s = leg.as_str().ok_or(AuthError::InvalidUuid)?;
            parse_uuid_claim(s)?
        } else {
            uuid_from_xuid(&xuid)
        };
        let cpk = claims
            .get("cpk")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidClientKey)?;
        let (client_key, client_der) = key_from_base64_der(cpk)?;
        let _client_data =
            self.verify_client_data(client_data_jwt, &client_key, true, now)?;
        if require_authenticated && xuid.is_empty() {
            return Err(AuthError::AuthenticationRequired);
        }
        Ok(VerifiedIdentity {
            xuid: Some(xuid),
            username,
            uuid,
            authenticated: true,
            client_key,
            client_key_der: client_der,
            playfab_id: claims
                .get("mid")
                .and_then(Value::as_str)
                .map(str::to_string),
            title_id: claims
                .get("tid")
                .and_then(Value::as_str)
                .map(str::to_string),
            method: "openid",
        })
    }

    fn verify_legacy_chain(
        &self,
        chain: &[String],
        client_data_jwt: &str,
        now: u64,
        require_authenticated: bool,
    ) -> Result<VerifiedIdentity, AuthError> {
        if chain.len() != 1 && chain.len() != 3 {
            return Err(AuthError::Malformed);
        }
        // Token 0 is self-signed; its header x5u names the initial key.
        let tok0 = parse_jwt(&chain[0])?;
        header_alg_es384(&tok0)?;
        let x5u0 = tok0
            .header
            .get("x5u")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidClientKey)?;
        let (mut current_key, mut current_der) = key_from_base64_der(x5u0)?;
        verify_jwt_sig(&tok0, &current_key)?;
        check_time(&tok0.payload, now, self.clock_skew_secs, true)?;
        if let Some(next) = identity_public_key_claim(&tok0.payload)? {
            current_der = next.to_spki_der();
            current_key = next;
        }
        if chain.len() == 1 {
            // A single self-signed token is never authenticated:
            // require_authenticated must refuse it here, not rely
            // on every caller re-checking `authenticated`.
            if require_authenticated {
                return Err(AuthError::AuthenticationRequired);
            }
            let (username, uuid, xuid, title_id, playfab_id) =
                parse_extra_data(&tok0.payload)?;
            if xuid.is_some() {
                return Err(AuthError::InvalidIdentity);
            }
            validate_username(&username, false)?;
            self.verify_client_data(client_data_jwt, &current_key, false, now)?;
            return Ok(VerifiedIdentity {
                xuid: None,
                username,
                uuid,
                authenticated: false,
                client_key: current_key,
                client_key_der: current_der,
                playfab_id,
                title_id,
                method: "legacy_chain",
            });
        }
        // Three-token authenticated chain. The update after token 0 must
        // point at the trusted Mojang root for the chain to count as
        // authenticated (same check as gophertunnel/PocketMine).
        let authenticated = current_key == self.root_key;
        let tok1 = parse_jwt(&chain[1])?;
        header_alg_es384(&tok1)?;
        verify_jwt_sig(&tok1, &current_key)?;
        check_time(&tok1.payload, now, self.clock_skew_secs, true)?;
        check_issuer(&tok1.payload, MOJANG_ISSUER)?;
        if let Some(next) = identity_public_key_claim(&tok1.payload)? {
            current_der = next.to_spki_der();
            current_key = next;
        }
        let tok2 = parse_jwt(&chain[2])?;
        header_alg_es384(&tok2)?;
        verify_jwt_sig(&tok2, &current_key)?;
        check_time(&tok2.payload, now, self.clock_skew_secs, true)?;
        check_issuer(&tok2.payload, MOJANG_ISSUER)?;
        if let Some(next) = identity_public_key_claim(&tok2.payload)? {
            current_der = next.to_spki_der();
            current_key = next;
        }
        let (username, uuid, xuid_opt, title_id, playfab_id) =
            parse_extra_data(&tok2.payload)?;
        let has_xuid = xuid_opt.is_some();
        if authenticated != has_xuid {
            return Err(AuthError::InvalidIdentity);
        }
        if require_authenticated && !authenticated {
            return Err(AuthError::AuthenticationRequired);
        }
        validate_username(&username, authenticated)?;
        self.verify_client_data(client_data_jwt, &current_key, false, now)?;
        Ok(VerifiedIdentity {
            xuid: xuid_opt,
            username,
            uuid,
            authenticated,
            client_key: current_key,
            client_key_der: current_der,
            playfab_id,
            title_id,
            method: "legacy_chain",
        })
    }
}

fn parse_extra_data(
    claims: &Value,
) -> Result<(String, [u8; 16], Option<String>, Option<String>, Option<String>), AuthError>
{
    let extra = claims
        .get("extraData")
        .filter(|v| v.is_object())
        .ok_or(AuthError::InvalidIdentity)?;
    let username = extra
        .get("displayName")
        .and_then(Value::as_str)
        .ok_or(AuthError::InvalidIdentity)?
        .to_string();
    let identity = extra
        .get("identity")
        .and_then(Value::as_str)
        .ok_or(AuthError::InvalidUuid)?;
    let uuid = parse_uuid_claim(identity)?;
    let xuid = match extra.get("XUID").or_else(|| extra.get("xuid")) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) => Some(validate_xuid(s)?),
        Some(_) => return Err(AuthError::InvalidXuid),
    };
    let title_id = extra
        .get("titleId")
        .and_then(claim_string_or_number);
    let playfab_id = extra
        .get("PlayFabID")
        .or_else(|| extra.get("PlayFabId"))
        .or_else(|| extra.get("mid"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((username, uuid, xuid, title_id, playfab_id))
}

/// Parse the raw login auth JSON (the `chain`/`Certificate`/`Token` object)
/// into the fields `AuthVerifier::verify_login` consumes. Used by tests and
/// available to callers that hold the raw auth JSON.
pub fn parse_auth_info(
    auth_json: &str,
) -> Result<(Option<i64>, Vec<String>, Option<String>), AuthError> {
    if auth_json.len() > 512 * 1024 {
        return Err(AuthError::Malformed);
    }
    let root: Value =
        serde_json::from_str(auth_json).map_err(|_| AuthError::Malformed)?;
    if !root.is_object() {
        return Err(AuthError::Malformed);
    }
    let auth_type = match root.get("AuthenticationType") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(n.as_i64().ok_or(AuthError::Malformed)?),
        Some(Value::String(s)) => {
            Some(s.parse::<i64>().map_err(|_| AuthError::Malformed)?)
        }
        Some(_) => return Err(AuthError::Malformed),
    };
    let token = root
        .get("Token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut chain = Vec::new();
    if let Some(Value::Array(items)) = root.get("chain") {
        for item in items {
            let s = item.as_str().ok_or(AuthError::Malformed)?;
            chain.push(s.to_string());
        }
    }
    if chain.is_empty() {
        if let Some(cert) = root.get("Certificate") {
            match cert {
                Value::String(s) if !s.is_empty() => {
                    if let Ok(nested) = serde_json::from_str::<Value>(s) {
                        if let Some(Value::Array(items)) = nested.get("chain") {
                            for item in items {
                                let t = item
                                    .as_str()
                                    .ok_or(AuthError::Malformed)?;
                                if !t.is_empty() {
                                    chain.push(t.to_string());
                                }
                            }
                        }
                    }
                }
                Value::Array(items) => {
                    for item in items {
                        let t = item.as_str().ok_or(AuthError::Malformed)?;
                        chain.push(t.to_string());
                    }
                }
                Value::Object(map) => {
                    if let Some(Value::Array(items)) = map.get("chain") {
                        for item in items {
                            let t = item.as_str().ok_or(AuthError::Malformed)?;
                            if !t.is_empty() {
                                chain.push(t.to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if chain.len() > 16 {
        return Err(AuthError::Malformed);
    }
    Ok((auth_type, chain, token))
}

pub fn current_unix_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parsed login credentials plus replay metadata, prepared before a
/// worker-thread verification job so all parsing/crypto stays off the
/// tick thread.
#[derive(Clone, Debug)]
pub struct LoginEvidence {
    pub auth_type: Option<i64>,
    pub chain: Vec<String>,
    pub token: Option<String>,
    pub client_data_jwt: String,
    pub replay_digest: [u8; 32],
    pub expires_at: u64,
}

pub fn prepare_login_evidence(
    auth_json: &str,
    client_data_jwt: &str,
    now: u64,
) -> Result<LoginEvidence, AuthError> {
    if auth_json.is_empty() || client_data_jwt.is_empty() {
        return Err(AuthError::MissingCredentials);
    }
    // Bounded evidence: a real chain/token is a few KB and
    // ClientData (skin/cape/geometry) stays well under 4 MiB.
    // Anything larger is refused before JSON/base64 work.
    if auth_json.len() > 512 * 1024
        || client_data_jwt.len() > 4 * 1024 * 1024
    {
        return Err(AuthError::Malformed);
    }
    let (auth_type, chain, token) = parse_auth_info(auth_json)?;
    if chain.len() > 3 {
        return Err(AuthError::Malformed);
    }
    let replay_digest =
        login_replay_digest(token.as_deref(), &chain, client_data_jwt);
    // Keep the replay entry at least as long as any embedded token can
    // still validate (exp + clock skew). No shorter cap: an entry
    // dropped while its token still verifies would reopen replay.
    // Memory stays bounded by the cache entry count, not the TTL.
    let mut expires_at = now.saturating_add(300);
    let mut extend = |tok: &str| {
        if let Ok(parsed) = parse_jwt(tok) {
            if let Some(exp) = parsed.payload.get("exp").and_then(Value::as_u64) {
                let candidate = exp.saturating_add(CLOCK_DRIFT_MAX);
                if candidate > expires_at {
                    expires_at = candidate;
                }
            }
        }
    };
    if let Some(tok) = &token {
        extend(tok);
    }
    for tok in &chain {
        if !tok.is_empty() {
            extend(tok);
        }
    }
    Ok(LoginEvidence {
        auth_type,
        chain,
        token,
        client_data_jwt: client_data_jwt.to_string(),
        replay_digest,
        expires_at,
    })
}

impl LoginEvidence {
    pub fn verify(
        &self,
        verifier: &AuthVerifier,
        now: u64,
        require_authenticated: bool,
    ) -> Result<VerifiedIdentity, AuthError> {
        verifier.verify_login(
            self.auth_type,
            &self.chain,
            self.token.as_deref(),
            &self.client_data_jwt,
            now,
            require_authenticated,
        )
    }
}

#[derive(Debug)]
pub struct AuthSuccess {
    pub identity: VerifiedIdentity,
    pub replay_digest: [u8; 32],
    pub expires_at: u64,
    /// ServerToClientHandshake JWT + derived cipher, created on
    /// the worker thread so ephemeral key generation, ECDH and
    /// signing never stall the tick thread.
    pub handshake: (String, PacketCipher),
}

/// Fixed-size background worker pool for authentication verification.
/// Tick-thread callers submit a closure (the worker runs all expensive
/// crypto and forwards its result through the normal game message queue);
/// `try_send` never blocks. No worker thread is spawned when construction
/// fails, and callers fail closed/fall back explicitly.
pub struct AuthWorkers {
    tx: flume::Sender<Box<dyn FnOnce() + Send + 'static>>,
}

impl AuthWorkers {
    pub fn new(workers: usize) -> Option<Self> {
        let workers = workers.clamp(1, 8);
        // Bounded queue: a login flood must fail closed at
        // submit time, never pile unbounded evidence (each job
        // owns the full chain + ClientData) behind slow crypto.
        let (tx, rx) =
            flume::bounded::<Box<dyn FnOnce() + Send + 'static>>(64);
        let mut spawned = 0usize;
        for i in 0..workers {
            let rx = rx.clone();
            if std::thread::Builder::new()
                .name(format!("velors-auth-{i}"))
                .spawn(move || {
                    while let Ok(job) = rx.recv() {
                        // A panicking job (hostile input reaching
                        // a bug) must not kill the worker: the
                        // pool would silently shrink until every
                        // verified login fails until restart.
                        let _ = std::panic::catch_unwind(
                            std::panic::AssertUnwindSafe(job));
                    }
                })
                .is_ok()
            {
                spawned += 1;
            }
        }
        if spawned == 0 {
            None
        } else {
            Some(Self { tx })
        }
    }

    pub fn submit<F>(&self, job: F) -> bool
    where
        F: FnOnce() + Send + 'static,
    {
        self.tx.try_send(Box::new(job)).is_ok()
    }
}

/// Stable access-list identity key for a verified login. XUID wins for
/// Xbox-authenticated accounts (stable across name changes); otherwise the
/// verified UUID is used. `None` for unverified offline identities so
/// legacy name lists keep working unchanged.
pub fn verified_identity_key(identity: &VerifiedIdentity) -> Option<String> {
    if !identity.authenticated {
        return None;
    }
    if let Some(xuid) = &identity.xuid {
        return Some(format!("xuid:{xuid}"));
    }
    Some(format!("uuid:{}", crate::packets::uuid_to_string(&identity.uuid)))
}

/// True when a *name* collides with the stable identity-key
/// namespace (`xuid:<id>` / `uuid:<uuid>`). Access lists and
/// permission grants store both legacy names and identity keys
/// in one map, so an unverified login naming itself
/// `xuid:<victim>` would otherwise inherit that identity's
/// op/whitelist/grant entries. Such names are refused at login
/// and never honoured as a name lookup.
pub fn is_reserved_identity_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    lower.starts_with("xuid:") || lower.starts_with("uuid:")
}

pub fn identity_lookup_keys(
    xuid: Option<&str>,
    uuid: &[u8; 16],
) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(xuid) = xuid.filter(|x| !x.is_empty()) {
        keys.push(format!("xuid:{xuid}"));
    }
    keys.push(format!("uuid:{}", crate::packets::uuid_to_string(uuid)));
    keys
}

/// Replace a legacy lowercase name entry with its verified identity key.
/// Returns true when the set changed (caller backs up + persists). If the
/// identity key already exists the legacy entry is still dropped so name
/// spoofing stops matching.
pub fn migrate_set_entry(
    entries: &mut std::collections::HashSet<String>,
    legacy_name: &str,
    identity_key: &str,
) -> bool {
    if is_reserved_identity_name(legacy_name)
        || !is_reserved_identity_name(identity_key)
    {
        return false;
    }
    let legacy = legacy_name.to_lowercase();
    if !entries.remove(&legacy) {
        return false;
    }
    entries.insert(identity_key.to_string());
    true
}

/// Map variant for bans (legacy name -> reason). Keeps the original reason.
pub fn migrate_ban_entry(
    bans: &mut HashMap<String, String>,
    legacy_name: &str,
    identity_key: &str,
) -> bool {
    if is_reserved_identity_name(legacy_name)
        || !is_reserved_identity_name(identity_key)
    {
        return false;
    }
    let legacy = legacy_name.to_lowercase();
    let Some(reason) = bans.remove(&legacy) else {
        return false;
    };
    bans.entry(identity_key.to_string()).or_insert(reason);
    true
}

// ---------------------------------------------------------------------------
// Replay cache
// ---------------------------------------------------------------------------

/// Bounded TTL cache of consumed login evidence digests. A replayed login
/// packet (same chain/token + client-data signature) is rejected until the
/// evidence naturally expires.
#[derive(Clone, Debug, Default)]
pub struct ReplayCache {
    entries: HashMap<[u8; 32], u64>,
    last_prune: u64,
}

impl ReplayCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true when the digest is fresh and records it until
    /// `expires_at`; returns false if it is already present.
    pub fn check_and_insert(
        &mut self,
        digest: [u8; 32],
        now: u64,
        expires_at: u64,
        max_entries: usize,
    ) -> bool {
        self.prune(now);
        if let Some(&exp) = self.entries.get(&digest) {
            if exp > now {
                return false;
            }
            self.entries.remove(&digest);
        }
        if self.entries.len() >= max_entries.max(1) {
            // Full of unexpired digests: fail closed. Evicting
            // an unexpired entry to admit a new login would let
            // a flood of valid logins reopen replay of the
            // evicted evidence while its token still verifies.
            self.entries.retain(|_, exp| *exp > now);
            if self.entries.len() >= max_entries.max(1) {
                return false;
            }
        }
        self.entries.insert(digest, expires_at.max(now + 1));
        true
    }

    pub fn prune(&mut self, now: u64) {
        if now.saturating_sub(self.last_prune) < 60 {
            return;
        }
        self.last_prune = now;
        self.entries.retain(|_, exp| *exp > now);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Digest of the complete login auth evidence (auth tokens + client data
/// JWT) for replay tracking.
pub fn login_replay_digest(
    token: Option<&str>,
    chain: &[String],
    client_data_jwt: &str,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"velors-login-replay-v1\0");
    // Length-prefixed fields: no boundary ambiguity between
    // token / chain entries / client data.
    let mut field = |h: &mut Sha256, tag: &[u8], value: &str| {
        h.update(tag);
        h.update((value.len() as u64).to_le_bytes());
        h.update(value.as_bytes());
    };
    if let Some(t) = token {
        field(&mut h, b"t:", t);
    }
    for c in chain {
        field(&mut h, b"c:", c);
    }
    field(&mut h, b"d:", client_data_jwt);
    let d = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
}

// ---------------------------------------------------------------------------
// Handshake + packet encryption (AES-256-CTR fake GCM + SHA-256 checksum)
// ---------------------------------------------------------------------------

pub fn derive_encryption_key(shared_secret_x: &[u8; 48], salt: &[u8; 16]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(shared_secret_x);
    let d = h.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&d);
    key
}

/// Packet cipher state after the encryption handshake. Encryption runs on
/// the batch body after the `0xFE` batch header (compression-type byte +
/// framed packets + 8-byte checksum), matching gophertunnel/PocketMine.
impl std::fmt::Debug for PacketCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PacketCipher")
            .field("send_counter", &self.send_counter)
            .field("recv_counter", &self.recv_counter)
            .finish_non_exhaustive()
    }
}

// Deliberately not Clone: cloning a live cipher would duplicate
// the CTR keystream + checksum counter state.
pub struct PacketCipher {
    key: [u8; 32],
    enc: AesCtr,
    dec: AesCtr,
    send_counter: u64,
    recv_counter: u64,
}

impl PacketCipher {
    pub fn new(key: [u8; 32]) -> Self {
        let mut iv = [0u8; 16];
        iv[..12].copy_from_slice(&key[..12]);
        iv[12] = 0;
        iv[13] = 0;
        iv[14] = 0;
        iv[15] = 2;
        Self {
            key,
            enc: AesCtr::new(&key, &iv),
            dec: AesCtr::new(&key, &iv),
            send_counter: 0,
            recv_counter: 0,
        }
    }

    fn checksum(key: &[u8; 32], counter: u64, payload: &[u8]) -> [u8; 8] {
        let mut h = Sha256::new();
        h.update(counter.to_le_bytes());
        h.update(payload);
        h.update(key);
        let d = h.finalize();
        let mut out = [0u8; 8];
        out.copy_from_slice(&d[..8]);
        out
    }

    pub fn encrypt(&mut self, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(payload.len() + 8);
        out.extend_from_slice(payload);
        out.extend_from_slice(&Self::checksum(
            &self.key,
            self.send_counter,
            payload,
        ));
        self.send_counter = self.send_counter.wrapping_add(1);
        self.enc.apply(&mut out);
        out
    }

    pub fn decrypt(&mut self, encrypted: &[u8]) -> Result<Vec<u8>, AuthError> {
        if encrypted.len() < 9 {
            return Err(AuthError::Checksum);
        }
        let mut buf = encrypted.to_vec();
        self.dec.apply(&mut buf);
        let split = buf.len() - 8;
        let (payload, received) = buf.split_at(split);
        let expected = Self::checksum(&self.key, self.recv_counter, payload);
        let mut diff = 0u8;
        for i in 0..8 {
            diff |= received[i] ^ expected[i];
        }
        if diff != 0 {
            return Err(AuthError::Checksum);
        }
        self.recv_counter = self.recv_counter.wrapping_add(1);
        buf.truncate(split);
        Ok(buf)
    }
}

pub fn build_server_handshake_jwt(
    server_key: &PrivateKey,
    salt: &[u8; 16],
) -> Option<String> {
    let server_pub = server_key.public_key();
    let header = json!({
        "x5u": base64_std_encode(&server_pub.to_spki_der()),
        "alg": "ES384",
    });
    let payload = json!({
        "salt": base64_std_encode(salt),
    });
    sign_jwt_es384(&header, &payload, server_key)
}

/// Parse and verify a ServerToClientHandshake JWT, returning the server's
/// ephemeral public key and the 16-byte salt.
pub fn parse_server_handshake_jwt(
    jwt: &str,
) -> Result<(PublicKey, [u8; 16]), AuthError> {
    let parsed = parse_jwt(jwt)?;
    header_alg_es384(&parsed)?;
    let x5u = parsed
        .header
        .get("x5u")
        .and_then(Value::as_str)
        .ok_or(AuthError::InvalidClientKey)?;
    let (key, _) = key_from_base64_der(x5u)?;
    verify_jwt_sig(&parsed, &key)?;
    let salt_b64 = parsed
        .payload
        .get("salt")
        .and_then(Value::as_str)
        .ok_or(AuthError::Malformed)?;
    let salt_bytes = base64_decode(salt_b64).ok_or(AuthError::Malformed)?;
    if salt_bytes.len() != 16 {
        return Err(AuthError::Malformed);
    }
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&salt_bytes);
    Ok((key, salt))
}

/// Server side of the encryption handshake: generate an ephemeral P-384
/// key + 16-byte salt, derive the shared key against the client's verified
/// public key, and return `(handshake_jwt, packet_cipher)`.
pub fn create_server_handshake(
    client_key: &PublicKey,
) -> Option<(String, PacketCipher)> {
    let server_key = PrivateKey::generate()?;
    let mut salt = [0u8; 16];
    if !os_random(&mut salt) {
        return None;
    }
    let shared = server_key.ecdh_secret(client_key)?;
    let jwt = build_server_handshake_jwt(&server_key, &salt)?;
    let key = derive_encryption_key(&shared, &salt);
    Some((jwt, PacketCipher::new(key)))
}

/// Client side of the handshake (used by tests and a future client):
/// verify the server JWT, derive the same packet cipher from `client_key`.
pub fn complete_client_handshake(
    jwt: &str,
    client_key: &PrivateKey,
) -> Option<PacketCipher> {
    let (server_pub, salt) = parse_server_handshake_jwt(jwt).ok()?;
    let shared = client_key.ecdh_secret(&server_pub)?;
    let key = derive_encryption_key(&shared, &salt);
    Some(PacketCipher::new(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth_crypto::to_be48;

    fn key_from(n: u8) -> PrivateKey {
        let mut b = [0u8; 48];
        b[47] = n;
        PrivateKey::from_be48(&b).unwrap()
    }

    fn uuid_str(u: &[u8; 16]) -> String {
        crate::packets::uuid_to_string(u)
    }

    fn sample_uuid() -> [u8; 16] {
        [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb,
            0xcc, 0xdd, 0xee, 0xff, 0x01,
        ]
    }

    fn self_signed_token(
        client: &PrivateKey,
        now: u64,
        xname: &str,
        extra: Option<(&str, &str)>,
    ) -> String {
        let pub_der = base64_std_encode(&client.public_key().to_spki_der());
        let mut claims = json!({
            "xname": xname,
            "leguuid": uuid_str(&sample_uuid()),
            "cpk": pub_der,
            "aud": MOJANG_AUDIENCE,
            "exp": now + 600,
            "nbf": now - 10,
        });
        if let Some((k, v)) = extra {
            claims[k] = json!(v);
        }
        let header = json!({"alg": "ES384", "x5u": pub_der});
        sign_jwt_es384(&header, &claims, client).unwrap()
    }

    fn client_data(client: &PrivateKey, extra_x5u: bool) -> String {
        let mut header = json!({"alg": "ES384"});
        if extra_x5u {
            let pub_der = base64_std_encode(&client.public_key().to_spki_der());
            header["x5u"] = json!(pub_der);
        }
        sign_jwt_es384(
            &header,
            &json!({
                "DeviceOS": 1,
                "GameVersion": "1.21.60",
                "LanguageCode": "en_US",
                "ServerAddress": "127.0.0.1:19132",
                "SkinId": "test",
                "SkinResourcePatch": base64_std_encode(b"{\"geometry\":{\"default\":\"geometry.humanoid.custom\"}}"),
            }),
            client,
        )
        .unwrap()
    }

    #[test]
    fn mojang_root_key_parses_and_roundtrips() {
        let key = mojang_root_key().unwrap();
        let der = key.to_spki_der();
        assert_eq!(der.len(), 120);
        assert_eq!(
            base64_std_encode(&der),
            MOJANG_ROOT_KEY_DER_B64
        );
        let reparsed = PublicKey::parse_spki_der(&der).unwrap();
        assert_eq!(reparsed, key);
    }

    #[test]
    fn base64_roundtrip_and_reject_options() {
        for data in [&b""[..], b"a", b"ab", b"abc", b"hello world!"] {
            let enc = base64_std_encode(data);
            assert_eq!(base64_decode(&enc).unwrap(), data);
            let url = base64url_encode(data);
            assert_eq!(base64_decode(&url).unwrap(), data);
        }
        assert!(base64_decode("!!!!").is_none());
        assert!(base64_decode("a").is_none());
        assert!(base64_decode("====").is_none());
        assert!(base64_decode("ab==").is_none()); // non-zero trailing bits
        assert!(base64_decode("AAA=").is_some());
    }

    #[test]
    fn jwt_verify_and_tamper_rejection() {
        let client = key_from(31);
        let other = key_from(32);
        let now = 1_700_000_000u64;
        let token = self_signed_token(&client, now, "Alex", None);
        let parsed = parse_jwt(&token).unwrap();
        assert_eq!(parsed.header["alg"], "ES384");
        assert!(verify_jwt_sig(&parsed, &client.public_key()).is_ok());
        assert_eq!(
            verify_jwt_sig(&parsed, &other.public_key()),
            Err(AuthError::BadSignature)
        );
        // Tamper payload segment without re-signing.
        let mut parts: Vec<&str> = token.split('.').collect();
        let bad_payload = base64url_encode(b"{\"xname\":\"Evil\"}");
        parts[1] = &bad_payload;
        let tampered = parts.join(".");
        let parsed_bad = parse_jwt(&tampered).unwrap();
        assert_eq!(
            verify_jwt_sig(&parsed_bad, &client.public_key()),
            Err(AuthError::BadSignature)
        );
    }

    #[test]
    fn jwt_rejects_alg_none_and_wrong_alg() {
        let client = key_from(33);
        let now = 1_700_000_000u64;
        let pub_der = base64_std_encode(&client.public_key().to_spki_der());
        let header = json!({"alg": "none", "x5u": pub_der});
        let claims = json!({
            "xname": "Alex",
            "leguuid": uuid_str(&sample_uuid()),
            "cpk": pub_der,
            "aud": MOJANG_AUDIENCE,
            "exp": now + 600,
        });
        let jwt = sign_jwt_es384(&header, &claims, &client).unwrap();
        let parsed = parse_jwt(&jwt).unwrap();
        assert_eq!(header_alg_es384(&parsed), Err(AuthError::UnsupportedAlgorithm));
        let verifier = AuthVerifier::with_root_key(key_from(99).public_key());
        let cd = client_data(&client, true);
        assert_eq!(
            verifier.verify_login(Some(2), &[], Some(&jwt), &cd, now, false),
            Err(AuthError::UnsupportedAlgorithm)
        );
    }

    #[test]
    fn jwt_expiry_and_not_before() {
        let client = key_from(34);
        let now = 1_700_000_000u64;
        let pub_der = base64_std_encode(&client.public_key().to_spki_der());
        let make = |claims: Value| -> String {
            sign_jwt_es384(
                &json!({"alg": "ES384", "x5u": pub_der}),
                &claims,
                &client,
            )
            .unwrap()
        };
        let base = json!({
            "xname": "Alex",
            "leguuid": uuid_str(&sample_uuid()),
            "cpk": pub_der,
            "aud": MOJANG_AUDIENCE,
        });
        let mut expired = base.clone();
        expired["exp"] = json!(now - CLOCK_DRIFT_MAX - 1);
        let mut future = base.clone();
        future["exp"] = json!(now + 600);
        future["nbf"] = json!(now + CLOCK_DRIFT_MAX + 1);
        let mut missing_exp = base;
        missing_exp["nbf"] = json!(now - 10);
        let verifier = AuthVerifier::with_root_key(key_from(99).public_key());
        // verify_time-level checks (use token with valid signature/key).
        let check = |tok: &str, expect: AuthError| {
            let p = parse_jwt(tok).unwrap();
            assert!(verify_jwt_sig(&p, &client.public_key()).is_ok());
            assert_eq!(
                check_time(&p.payload, now, CLOCK_DRIFT_MAX, true),
                Err(expect)
            );
        };
        check(&make(expired), AuthError::Expired);
        check(&make(future), AuthError::NotYetValid);
        let missing = make(missing_exp);
        let p = parse_jwt(&missing).unwrap();
        assert_eq!(
            check_time(&p.payload, now, CLOCK_DRIFT_MAX, true),
            Err(AuthError::Malformed)
        );
        let cd = client_data(&client, true);
        // End-to-end expired self-signed login is also rejected.
        let expired_tok = make({
            let mut c = json!({
                "xname": "Alex",
                "leguuid": uuid_str(&sample_uuid()),
                "cpk": pub_der,
                "aud": MOJANG_AUDIENCE,
                "exp": now - CLOCK_DRIFT_MAX - 1,
            });
            c["exp"] = json!(now - CLOCK_DRIFT_MAX - 1);
            c
        });
        assert_eq!(
            verifier.verify_login(Some(2), &[], Some(&expired_tok), &cd, now, false),
            Err(AuthError::Expired)
        );
    }

    #[test]
    fn self_signed_modern_login_binds_client_data() {
        let client = key_from(35);
        let now = 1_700_000_000u64;
        let token = self_signed_token(&client, now, "OfflineAlex", None);
        let cd = client_data(&client, true);
        let verifier = AuthVerifier::with_root_key(key_from(99).public_key());
        let id = verifier
            .verify_login(Some(2), &[], Some(&token), &cd, now, false)
            .unwrap();
        assert!(!id.authenticated);
        assert_eq!(id.xuid, None);
        assert_eq!(id.username, "OfflineAlex");
        assert_eq!(id.uuid, sample_uuid());
        assert_eq!(id.client_key, client.public_key());
        // Online mode requires an authenticated identity.
        assert_eq!(
            verifier.verify_login(Some(2), &[], Some(&token), &cd, now, true),
            Err(AuthError::AuthenticationRequired)
        );
        // Self-signed token must not claim an XUID.
        let with_xid =
            self_signed_token(&client, now, "OfflineAlex", Some(("xid", "2535412345678901")));
        assert_eq!(
            verifier.verify_login(Some(2), &[], Some(&with_xid), &cd, now, false),
            Err(AuthError::InvalidIdentity)
        );
        // Client data signed by another key is rejected.
        let other = key_from(36);
        let forged_cd = client_data(&other, true);
        assert_eq!(
            verifier.verify_login(Some(2), &[], Some(&token), &forged_cd, now, false),
            Err(AuthError::BadSignature)
        );
        // Missing/mismatched client data x5u is rejected.
        let no_x5u = client_data(&client, false);
        assert_eq!(
            verifier.verify_login(Some(2), &[], Some(&token), &no_x5u, now, false),
            Err(AuthError::InvalidClientKey)
        );
        // Guest auth type is rejected.
        assert_eq!(
            verifier.verify_login(Some(1), &[], Some(&token), &cd, now, false),
            Err(AuthError::GuestUnsupported)
        );
        // Wrong audience is rejected.
        let pub_der = base64_std_encode(&client.public_key().to_spki_der());
        let bad_aud = sign_jwt_es384(
            &json!({"alg": "ES384", "x5u": pub_der}),
            &json!({
                "xname": "OfflineAlex",
                "leguuid": uuid_str(&sample_uuid()),
                "cpk": pub_der,
                "aud": "api://evil",
                "exp": now + 600,
            }),
            &client,
        )
        .unwrap();
        assert_eq!(
            verifier.verify_login(Some(2), &[], Some(&bad_aud), &cd, now, false),
            Err(AuthError::WrongAudience)
        );
    }

    fn legacy_chain(
        root: &PrivateKey,
        intermediate: &PrivateKey,
        client: &PrivateKey,
        now: u64,
        xuid: &str,
        expired_tok2: bool,
    ) -> Vec<String> {
        let root_der = base64_std_encode(&root.public_key().to_spki_der());
        let inter_der = base64_std_encode(&intermediate.public_key().to_spki_der());
        let client_der = base64_std_encode(&client.public_key().to_spki_der());
        let tok0 = sign_jwt_es384(
            &json!({"alg": "ES384", "x5u": client_der}),
            &json!({
                "identityPublicKey": root_der,
                "certificateAuthority": true,
                "exp": now + 3600,
                "nbf": now - 10,
            }),
            client,
        )
        .unwrap();
        let tok1 = sign_jwt_es384(
            &json!({"alg": "ES384", "x5u": root_der}),
            &json!({
                "iss": "Mojang",
                "identityPublicKey": inter_der,
                "exp": now + 3600,
                "nbf": now - 10,
            }),
            root,
        )
        .unwrap();
        let tok2_exp = if expired_tok2 { now - 1000 } else { now + 3600 };
        let tok2 = sign_jwt_es384(
            &json!({"alg": "ES384", "x5u": inter_der}),
            &json!({
                "iss": "Mojang",
                "identityPublicKey": client_der,
                "exp": tok2_exp,
                "nbf": now - 10,
                "extraData": {
                    "displayName": "XboxAlex",
                    "identity": uuid_str(&sample_uuid()),
                    "XUID": xuid,
                    "titleId": "1739947436",
                    "PlayFabID": "ABC123",
                },
            }),
            intermediate,
        )
        .unwrap();
        vec![tok0, tok1, tok2]
    }

    #[test]
    fn legacy_authenticated_chain_success_and_rejections() {
        let root = key_from(41);
        let intermediate = key_from(42);
        let client = key_from(43);
        let now = 1_700_000_000u64;
        let cd = client_data(&client, false);
        let verifier = AuthVerifier::with_root_key(root.public_key());
        let chain = legacy_chain(
            &root,
            &intermediate,
            &client,
            now,
            "2535412345678901",
            false,
        );
        let id = verifier
            .verify_login(None, &chain, None, &cd, now, true)
            .unwrap();
        assert!(id.authenticated);
        assert_eq!(id.xuid.as_deref(), Some("2535412345678901"));
        assert_eq!(id.username, "XboxAlex");
        assert_eq!(id.uuid, sample_uuid());
        assert_eq!(id.client_key, client.public_key());
        assert_eq!(id.method, "legacy_chain");
        // Tampered token 2 signature.
        let zero_sig = base64url_encode(&[0u8; 96]);
        let mut parts: Vec<&str> = chain[2].split('.').collect();
        parts[2] = &zero_sig;
        let bad_tok2 = parts.join(".");
        let mut bad_chain = chain.clone();
        bad_chain[2] = bad_tok2;
        assert_eq!(
            verifier.verify_login(None, &bad_chain, None, &cd, now, true),
            Err(AuthError::BadSignature)
        );
        // Expired token 2.
        let expired = legacy_chain(
            &root,
            &intermediate,
            &client,
            now,
            "2535412345678901",
            true,
        );
        assert_eq!(
            verifier.verify_login(None, &expired, None, &cd, now, true),
            Err(AuthError::Expired)
        );
        // Wrong root key means the chain is not authenticated: an XUID is
        // present but the trusted root wasn't reached, so reject.
        let other_verifier = AuthVerifier::with_root_key(key_from(44).public_key());
        assert_eq!(
            other_verifier.verify_login(None, &chain, None, &cd, now, true),
            Err(AuthError::InvalidIdentity)
        );
        // Self-signed 1-token chain has no XUID and is rejected online.
        let client_der = base64_std_encode(&client.public_key().to_spki_der());
        let self_tok = sign_jwt_es384(
            &json!({"alg": "ES384", "x5u": client_der}),
            &json!({
                "identityPublicKey": client_der,
                "exp": now + 3600,
                "extraData": {
                    "displayName": "OfflineAlex",
                    "identity": uuid_str(&sample_uuid()),
                },
            }),
            &client,
        )
        .unwrap();
        let self_cd = client_data(&client, false);
        let one = vec![self_tok];
        assert_eq!(
            verifier.verify_login(None, &one, None, &self_cd, now, true),
            Err(AuthError::AuthenticationRequired)
        );
        let self_id = verifier
            .verify_login(None, &one, None, &self_cd, now, false)
            .unwrap();
        assert!(!self_id.authenticated);
        assert_eq!(self_id.xuid, None);
        // Unexpected chain length.
        let two = vec![chain[0].clone(), chain[1].clone()];
        assert_eq!(
            verifier.verify_login(None, &two, None, &cd, now, true),
            Err(AuthError::Malformed)
        );
    }

    #[test]
    fn modern_full_token_requires_trusted_issuer_and_binds_cpk() {
        let issuer = key_from(51);
        let client = key_from(52);
        let now = 1_700_000_000u64;
        let pub_der = base64_std_encode(&client.public_key().to_spki_der());
        let iss = "https://authorization.franchise.minecraft-services.net";
        let make = |claims_override: Option<(&str, Value)>| -> String {
            let mut claims = json!({
                "iss": iss,
                "aud": MOJANG_AUDIENCE,
                "exp": now + 600,
                "nbf": now - 10,
                "xid": "2535412345678901",
                "xname": "XboxAlex",
                "cpk": pub_der,
                "mid": "PLAYFAB1",
                "tid": "20CA2",
            });
            if let Some((k, v)) = claims_override {
                claims[k] = v;
            }
            sign_jwt_es384(
                &json!({"alg": "ES384", "kid": "k1"}),
                &claims,
                &issuer,
            )
            .unwrap()
        };
        let token = make(None);
        let cd = client_data(&client, true);
        let verifier = AuthVerifier::with_root_key(key_from(99).public_key())
            .with_trusted_issuer(TrustedIssuer {
                issuer: iss.to_string(),
                key_id: Some("k1".to_string()),
                key: issuer.public_key(),
            });
        let id = verifier
            .verify_login(Some(0), &[], Some(&token), &cd, now, true)
            .unwrap();
        assert!(id.authenticated);
        assert_eq!(id.xuid.as_deref(), Some("2535412345678901"));
        assert_eq!(id.uuid, uuid_from_xuid("2535412345678901"));
        assert_eq!(id.username, "XboxAlex");
        assert_eq!(id.method, "openid");
        // No trusted issuer configured -> fail closed.
        let untrusted = AuthVerifier::with_root_key(key_from(99).public_key());
        assert_eq!(
            untrusted.verify_login(Some(0), &[], Some(&token), &cd, now, true),
            Err(AuthError::UntrustedKey)
        );
        // Wrong kid -> current_issuer mismatch.
        let wrong_kid = sign_jwt_es384(
            &json!({"alg": "ES384", "kid": "k2"}),
            &json!({
                "iss": iss, "aud": MOJANG_AUDIENCE, "exp": now + 600,
                "xid": "2535412345678901", "xname": "XboxAlex",
                "cpk": pub_der,
            }),
            &issuer,
        )
        .unwrap();
        assert_eq!(
            verifier.verify_login(Some(0), &[], Some(&wrong_kid), &cd, now, true),
            Err(AuthError::UntrustedKey)
        );
        // Missing XUID -> rejected.
        let no_xid = make(Some(("xid", json!(""))));
        assert_eq!(
            verifier.verify_login(Some(0), &[], Some(&no_xid), &cd, now, true),
            Err(AuthError::InvalidXuid)
        );
        // Non-numeric XUID -> rejected.
        let bad_xid = make(Some(("xid", json!("abc"))));
        assert_eq!(
            verifier.verify_login(Some(0), &[], Some(&bad_xid), &cd, now, true),
            Err(AuthError::InvalidXuid)
        );
        // Bad username for an authenticated account -> rejected.
        let bad_name = make(Some(("xname", json!("9BadName"))));
        assert_eq!(
            verifier.verify_login(Some(0), &[], Some(&bad_name), &cd, now, true),
            Err(AuthError::InvalidUsername)
        );
        // Client data signed by another key -> rejected.
        let other = key_from(53);
        let bad_cd = client_data(&other, true);
        assert_eq!(
            verifier.verify_login(Some(0), &[], Some(&token), &bad_cd, now, true),
            Err(AuthError::BadSignature)
        );
    }

    #[test]
    fn parse_auth_info_supports_legacy_and_nested_certificate() {
        let (t, chain, token) =
            parse_auth_info(r#"{"chain":["a","b"],"AuthenticationType":2}"#)
                .unwrap();
        assert_eq!(t, Some(2));
        assert_eq!(chain, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(token, None);
        let (t, chain, token) = parse_auth_info(
            r#"{"AuthenticationType":0,"Token":"tok","Certificate":"{\"chain\":[\"x\",\"y\"]}"}"#,
        )
        .unwrap();
        assert_eq!(t, Some(0));
        assert_eq!(chain, vec!["x".to_string(), "y".to_string()]);
        assert_eq!(token.as_deref(), Some("tok"));
        assert_eq!(
            parse_auth_info("not json"),
            Err(AuthError::Malformed)
        );
    }

    #[test]
    fn packet_cipher_reference_vector_and_tamper() {
        let mut key = [0u8; 32];
        for i in 0..32 {
            key[i] = i as u8;
        }
        let payload = b"velors-encryption-test-payload-0123456789abcdef";
        let mut server = PacketCipher::new(key);
        let encrypted = server.encrypt(payload);
        let expected: Vec<u8> = {
            let hex = "3167ba74b796ef7ee322e5f2c19d1102edfbf351830f720c591e89ea7c0d2d8230229dc89af725a04dc51d8eece24ed54540fa9fdd5f5d";
            (0..hex.len() / 2)
                .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
                .collect()
        };
        assert_eq!(encrypted, expected);
        let mut client = PacketCipher::new(key);
        assert_eq!(client.decrypt(&encrypted).unwrap(), payload);
        // Second packet uses counter 1: ciphertext differs, decrypt ok.
        let encrypted2 = server.encrypt(payload);
        assert_ne!(encrypted, encrypted2);
        assert_eq!(client.decrypt(&encrypted2).unwrap(), payload);
        // Tampering is rejected and does not advance the receive counter.
        let mut bad = encrypted2.clone();
        bad[10] ^= 0x80;
        assert_eq!(client.decrypt(&bad), Err(AuthError::Checksum));
        // Truncated payload rejected.
        assert_eq!(client.decrypt(&[0u8; 8]), Err(AuthError::Checksum));
        // Replay of a successfully consumed packet is rejected.
        let mut server3 = PacketCipher::new(key);
        let mut client3 = PacketCipher::new(key);
        let p1 = server3.encrypt(b"packet-one");
        assert_eq!(client3.decrypt(&p1).unwrap(), b"packet-one");
        assert_eq!(client3.decrypt(&p1), Err(AuthError::Checksum));
    }

    #[test]
    fn handshake_jwt_derives_same_key_both_sides() {
        let client_key = key_from(61);
        let (jwt, mut server_cipher) =
            create_server_handshake(&client_key.public_key()).unwrap();
        let (server_pub, salt) = parse_server_handshake_jwt(&jwt).unwrap();
        assert_eq!(server_pub.to_spki_der().len(), 120);
        let mut client_cipher =
            complete_client_handshake(&jwt, &client_key).unwrap();
        let shared_client = client_key.ecdh_secret(&server_pub).unwrap();
        let key = derive_encryption_key(&shared_client, &salt);
        let enc = server_cipher.encrypt(b"hello encrypted batch");
        assert_eq!(client_cipher.decrypt(&enc).unwrap(), b"hello encrypted batch");
        let mut check = PacketCipher::new(key);
        let enc2 = check.encrypt(b"hello encrypted batch");
        let mut client_cipher2 =
            complete_client_handshake(&jwt, &client_key).unwrap();
        assert_eq!(client_cipher2.decrypt(&enc2).unwrap(), b"hello encrypted batch");
        // Tampered handshake JWT is rejected.
        let mut parts: Vec<&str> = jwt.split('.').collect();
        let bad_sig = base64url_encode(&[7u8; 96]);
        parts[2] = &bad_sig;
        let bad = parts.join(".");
        assert_eq!(
            parse_server_handshake_jwt(&bad),
            Err(AuthError::BadSignature)
        );
    }

    #[test]
    fn client_data_claim_validation_rejects_bad_fields() {
        let base = json!({
            "DeviceOS": 7,
            "GameVersion": "1.21.60",
            "LanguageCode": "en_US",
            "ServerAddress": "127.0.0.1:19132",
            "SkinId": "test",
            "SkinResourcePatch": base64_std_encode(b"{}"),
            "UIProfile": 1,
        });
        assert!(validate_client_data_claims(&base).is_ok());
        let mut bad = base.clone();
        bad["DeviceOS"] = json!(16);
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["GameVersion"] = json!("1.21.x");
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["LanguageCode"] = json!("");
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["PlatformOfflineId"] = json!("not-a-uuid");
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["PlatformOnlineId"] = json!("123abc");
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["ServerAddress"] = json!("not an address");
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["SkinImageWidth"] = json!(64);
        bad["SkinImageHeight"] = json!(32);
        bad["SkinData"] = json!(base64_std_encode(&[0u8; 10]));
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        bad["SkinData"] = json!(base64_std_encode(&vec![0u8; 64 * 32 * 4]));
        assert!(validate_client_data_claims(&bad).is_ok());
        let mut bad = base.clone();
        bad["PlayFabId"] = json!("ABC123");
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["SkinResourcePatch"] = json!(base64_std_encode(b"not json"));
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["SkinId"] = json!("");
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["UIProfile"] = json!(3);
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        let mut bad = base.clone();
        bad["AnimatedImageData"] = json!([{"Image": "", "ImageWidth": 2, "ImageHeight": 2, "Type": 0}]);
        assert_eq!(validate_client_data_claims(&bad), Err(AuthError::InvalidClientData));
        // URL with duplicate trailing port is accepted, as newer clients send it.
        assert!(validate_server_address("https://example.com:19132:19132"));
        assert!(!validate_server_address("ftp://example.com:19132"));
    }

    #[test]
    fn replay_cache_ttl_and_bounds() {
        let mut cache = ReplayCache::new();
        let d = login_replay_digest(Some("tok"), &[], "cd");
        assert!(cache.check_and_insert(d, 100, 200, 8));
        assert!(!cache.check_and_insert(d, 100, 200, 8));
        assert_eq!(cache.len(), 1);
        cache.prune(201);
        assert!(cache.is_empty());
        // Once the old evidence expired and was pruned, a fresh
        // entry with the same digest is accepted under a new expiry.
        assert!(cache.check_and_insert(d, 201, 300, 8));
        let mut cache2 = ReplayCache::new();
        for i in 0..2u8 {
            let mut di = [0u8; 32];
            di[0] = i;
            assert!(cache2.check_and_insert(di, 100, 200 + i as u64, 2));
        }
        // Full of unexpired digests: fail closed, never evict
        // an unexpired entry (that would reopen its replay).
        let mut d3 = [0u8; 32];
        d3[0] = 9;
        assert!(!cache2.check_and_insert(d3, 100, 300, 2));
        assert_eq!(cache2.len(), 2);
        // An expired digest is reusable without waiting for prune.
        assert!(cache.check_and_insert(d, 400, 500, 8));
        assert!(!cache.check_and_insert(d, 400, 500, 8));
        // Current-time sanity for tests: xuid uuid helper does not panic.
        let _ = to_be48(&[0u64; 6]);
    }

    #[test]
    fn identity_keys_and_access_list_migration() {
        let identity = VerifiedIdentity {
            xuid: Some("2535412345678901".to_string()),
            username: "XboxAlex".to_string(),
            uuid: sample_uuid(),
            authenticated: true,
            client_key: key_from(61).public_key(),
            client_key_der: key_from(61).public_key().to_spki_der(),
            playfab_id: None,
            title_id: None,
            method: "legacy_chain",
        };
        assert_eq!(
            verified_identity_key(&identity).as_deref(),
            Some("xuid:2535412345678901")
        );
        let unauthenticated = VerifiedIdentity {
            authenticated: false,
            xuid: None,
            ..identity.clone()
        };
        assert_eq!(verified_identity_key(&unauthenticated), None);
        let keys = identity_lookup_keys(
            identity.xuid.as_deref(), &identity.uuid);
        assert_eq!(keys[0], "xuid:2535412345678901");
        assert!(keys[1].starts_with("uuid:"));
        // Migration replaces the legacy lowercase name; grants/ops move
        // to the stable identity key and a second run is a no-op.
        let mut set = std::collections::HashSet::new();
        set.insert("xboxalex".to_string());
        assert!(migrate_set_entry(&mut set, "XboxAlex", "xuid:2535412345678901"));
        assert!(!set.contains("xboxalex"));
        assert!(set.contains("xuid:2535412345678901"));
        assert!(!migrate_set_entry(&mut set, "XboxAlex", "xuid:2535412345678901"));
        let mut bans = HashMap::new();
        bans.insert("xboxalex".to_string(), "griefing".to_string());
        assert!(migrate_ban_entry(&mut bans, "XboxAlex", "xuid:2535412345678901"));
        assert_eq!(
            bans.get("xuid:2535412345678901").map(String::as_str),
            Some("griefing")
        );
        assert!(!bans.contains_key("xboxalex"));
    }

    #[test]
    fn single_token_chain_never_satisfies_require_authenticated() {
        let client = key_from(81);
        let now = 1_700_000_000u64;
        let client_der =
            base64_std_encode(&client.public_key().to_spki_der());
        let tok0 = sign_jwt_es384(
            &json!({"alg": "ES384", "x5u": client_der}),
            &json!({
                "exp": now + 3600,
                "nbf": now - 10,
                "extraData": {
                    "displayName": "OfflineAlex",
                    "identity": uuid_str(&sample_uuid()),
                },
            }),
            &client,
        )
        .unwrap();
        let cd = client_data(&client, false);
        let verifier = AuthVerifier::with_root_key(key_from(82).public_key());
        let id = verifier
            .verify_login(None, &[tok0.clone()], None, &cd, now, false)
            .unwrap();
        assert!(!id.authenticated);
        assert_eq!(
            verifier.verify_login(
                None, &[tok0], None, &cd, now, true),
            Err(AuthError::AuthenticationRequired));
    }

    #[test]
    fn evidence_caps_and_reserved_identity_names() {
        let now = 1_700_000_000u64;
        assert_eq!(
            prepare_login_evidence(
                &"x".repeat(512 * 1024 + 1), "cd", now)
                .unwrap_err(),
            AuthError::Malformed);
        assert_eq!(
            prepare_login_evidence(
                r#"{"chain":["a","b","c","d"]}"#, "cd", now)
                .unwrap_err(),
            AuthError::Malformed);
        assert!(is_reserved_identity_name("xuid:2535412345678901"));
        assert!(is_reserved_identity_name(" UUID:abc "));
        assert!(!is_reserved_identity_name("XboxAlex"));
        // Migration refuses a reserved legacy name or a
        // non-identity target.
        let mut set = std::collections::HashSet::new();
        set.insert("xuid:1".to_string());
        assert!(!migrate_set_entry(&mut set, "xuid:1", "xuid:2"));
        set.insert("steve".to_string());
        assert!(!migrate_set_entry(&mut set, "steve", "alex"));
        assert!(set.contains("steve"));
    }

    #[test]
    fn worker_pool_queue_is_bounded() {
        let workers = AuthWorkers::new(1).unwrap();
        let (release_tx, release_rx) = flume::bounded::<()>(1);
        let mut accepted = 0usize;
        for _ in 0..200 {
            let rx = release_rx.clone();
            if workers.submit(move || {
                let _ = rx.recv();
            }) {
                accepted += 1;
            } else {
                break;
            }
        }
        // 64 queued + at most the one already running.
        assert!(accepted <= 65, "accepted {accepted}");
        assert!(accepted >= 64, "accepted {accepted}");
        drop(release_tx);
    }

    #[test]
    fn worker_pool_runs_verification_and_fails_closed_on_invalid() {
        let workers = AuthWorkers::new(1).unwrap();
        let verifier = AuthVerifier::with_root_key(key_from(71).public_key());
        let client = key_from(72);
        let now = 1_700_000_000u64;
        let token = self_signed_token(&client, now, "OfflineAlex", None);
        let cd = client_data(&client, true);
        let worker_token = token.clone();
        let worker_cd = cd.clone();
        let worker_verifier = verifier.clone();
        let (tx, rx) = flume::bounded::<Result<VerifiedIdentity, AuthError>>(1);
        let submitted = workers.submit(move || {
            let mut evidence = prepare_login_evidence(
                &format!(
                    "{{\"AuthenticationType\":2,\"Token\":\"{}\"}}",
                    worker_token),
                &worker_cd,
                now,
            )
            .unwrap();
            let result = evidence.verify(&worker_verifier, now, false);
            let _ = tx.send(result);
            evidence.chain.clear();
        });
        assert!(submitted);
        let result = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let identity = result.unwrap();
        assert_eq!(identity.username, "OfflineAlex");
        assert!(!identity.authenticated);
        // Online mode requires an authenticated identity; the self-signed
        // chain must not be accepted.
        let evidence = prepare_login_evidence(
            &format!("{{\"AuthenticationType\":2,\"Token\":\"{}\"}}", token),
            &cd,
            now,
        )
        .unwrap();
        assert_eq!(
            evidence.verify(&verifier, now, true),
            Err(AuthError::AuthenticationRequired)
        );
    }
}
