//! Zero-dependency POSIX SSH transport for agentless config pushing.
//!
//! Invokes the local system `ssh` binary in non-interactive `BatchMode=yes`
//! mode (reusing `~/.ssh/config`, `ssh-agent`, and configured key files).
//! All file payloads and API keys travel exclusively through `ssh` stdin —
//! NEVER on command-line arguments or environment variables.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::{
    engine::general_purpose::{STANDARD as BASE64, STANDARD_NO_PAD as BASE64_NO_PAD},
    Engine as _,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    render::{RemoteFileCategory, RenderedRemoteFile},
    ssh_config::ValidatedSshTarget,
};

const SSH_KEYSCAN_TIMEOUT_SECS: u64 = 5;
const SSH_KEYSCAN_WALL_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshHostKeyTrustStatus {
    Known,
    UnknownFirstTime,
    ProbeFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostKeyFingerprint {
    pub algorithm: String,
    pub fingerprint_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostKeyCheck {
    pub status: SshHostKeyTrustStatus,
    pub lookup_host: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fingerprints: Vec<SshHostKeyFingerprint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostKeyConfirmation {
    pub confirmed: bool,
    pub expected_fingerprints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyTrustError {
    ConfirmationRequired,
    FingerprintMismatch,
    ProbeFailed(String),
}

impl HostKeyTrustError {
    pub fn message(&self) -> &str {
        match self {
            Self::ConfirmationRequired => {
                "首次连接此 SSH 主机，请先核对并勾选确认主机 SHA-256 指纹后再推送。"
            }
            Self::FingerprintMismatch => {
                "远端主机 SHA-256 指纹与已确认的值不一致，已中止推送。请重新预览并核对主机身份。"
            }
            Self::ProbeFailed(msg) => msg.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScannedHostKey {
    pub canonical_line: String,
    pub algorithm: String,
    pub fingerprint_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedSshEndpoint {
    pub connect_host: String,
    pub lookup_host: String,
    pub port: u16,
    pub known_hosts_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConnectionTestResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_home: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<SshFailureReason>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key: Option<SshHostKeyCheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SshFailureReason {
    ConnectionRefused,
    Timeout,
    AuthenticationFailed,
    HostKeyConfirmationRequired,
    HostKeyVerificationFailed,
    RemotePrerequisiteMissing,
    ConnectionFailed,
}

impl SshFailureReason {
    fn from_exit(code: i32, stderr: &str) -> Self {
        // Exit 255 alone covers DNS, network, host-key, authentication and other failures.
        // Remote programs may print similar text and exit with their own error codes.
        if code != 255 {
            return Self::ConnectionFailed;
        }
        for line in stderr.lines().rev().take(32) {
            let detail = line.trim().to_ascii_lowercase();
            if detail.contains("host key verification failed")
                || detail.contains("remote host identification has changed")
            {
                return Self::HostKeyVerificationFailed;
            }
            if detail.contains("connection refused") || detail.contains("连接被拒绝") {
                return Self::ConnectionRefused;
            }
            if detail.contains("timed out")
                || detail.contains("connection timeout")
                || detail.contains("operation timeout")
                || detail.contains("连接超时")
            {
                return Self::Timeout;
            }
            if detail.contains("permission denied (")
                || detail.contains("authentication failed")
                || detail.contains("too many authentication failures")
                || detail.contains("no supported authentication methods")
                || detail.contains("身份验证失败")
            {
                return Self::AuthenticationFailed;
            }
        }
        Self::ConnectionFailed
    }

    fn message(self) -> &'static str {
        match self {
            Self::ConnectionRefused => {
                "主机拒绝了 SSH 连接，请核对端口并检查远端 SSH 服务是否已启动。"
            }
            Self::Timeout => "SSH 连接超时，请检查网络、主机地址和端口后重试。",
            Self::AuthenticationFailed => "SSH 身份验证失败，请核对用户名、私钥和远端公钥授权。",
            Self::HostKeyConfirmationRequired => {
                "首次连接此 SSH 主机，请先核对并确认主机 SHA-256 指纹。"
            }
            Self::HostKeyVerificationFailed => "无法验证远端主机身份，请先向管理员核对主机指纹。",
            Self::RemotePrerequisiteMissing => "远端缺少 base64 命令，请安装后重试。",
            Self::ConnectionFailed => "未能确认 SSH 连接，请检查本机 SSH 客户端和主机配置后重试。",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePushFileAction {
    Create,
    Update,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePushFilePreview {
    pub remote_path: String,
    pub category: RemoteFileCategory,
    pub bytes: usize,
    pub mode: String,
    pub contains_secret: bool,
    pub action: RemotePushFileAction,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePushFileOutcome {
    pub remote_path: String,
    pub ok: bool,
    pub action: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePushApplyResult {
    pub ok: bool,
    pub backup_dir: String,
    pub outcomes: Vec<RemotePushFileOutcome>,
    pub warnings: Vec<String>,
}

fn configure_background_command(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "macos")]
    let _ = cmd;
}

fn format_ssh_config_path_option(key: &str, path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(target_os = "windows")]
    let normalized = raw.replace('\\', "/");
    #[cfg(target_os = "macos")]
    let normalized = raw.into_owned();
    if normalized.chars().any(char::is_whitespace) && !normalized.contains('"') {
        format!("{key}=\"{normalized}\"")
    } else {
        format!("{key}={normalized}")
    }
}

fn build_base_ssh_command(
    target: &ValidatedSshTarget,
    pinned_known_hosts: Option<&Path>,
) -> Command {
    let mut cmd = Command::new("ssh");
    configure_background_command(&mut cmd);
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=10",
        "-o",
        "ServerAliveCountMax=3",
        "-o",
        "StrictHostKeyChecking=yes",
        "-T",
    ]);
    if let Some(kh_path) = pinned_known_hosts {
        #[cfg(target_os = "macos")]
        let global_kh = "GlobalKnownHostsFile=/dev/null";
        #[cfg(target_os = "windows")]
        let global_kh = "GlobalKnownHostsFile=none";
        cmd.arg("-o")
            .arg(format_ssh_config_path_option("UserKnownHostsFile", kh_path))
            .arg("-o")
            .arg(global_kh);
    }
    if let Some(port) = target.port {
        cmd.arg("-p").arg(port.to_string());
    }
    if let Some(identity) = target.identity_file.as_deref() {
        cmd.arg("-i").arg(identity);
    }
    cmd.arg("--").arg(&target.destination);
    cmd
}

pub(crate) fn extract_target_host(destination: &str) -> &str {
    destination
        .split_once('@')
        .map(|(_, host)| host)
        .unwrap_or(destination)
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

fn is_safe_host_token(host: &str) -> bool {
    let bare = strip_ipv6_brackets(host);
    !bare.is_empty()
        && bare.len() <= 253
        && !host.starts_with('-')
        && !bare.starts_with('-')
        && bare
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

fn is_safe_lookup_host_token(lookup_host: &str) -> bool {
    if let Some(rest) = lookup_host.strip_prefix('[') {
        let Some((inner, port_str)) = rest.split_once("]:") else {
            return false;
        };
        let Ok(port) = port_str.parse::<u16>() else {
            return false;
        };
        return port > 0 && is_safe_host_token(inner);
    }
    is_safe_host_token(lookup_host)
}

fn is_safe_key_algorithm(alg: &str) -> bool {
    !alg.is_empty()
        && alg.len() <= 64
        && alg
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic())
        && alg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '@'))
}

pub(crate) fn format_known_hosts_lookup(host: &str, port: Option<u16>) -> String {
    let bare = strip_ipv6_brackets(host);
    match port.unwrap_or(22) {
        22 => bare.to_string(),
        p => format!("[{bare}]:{p}"),
    }
}

pub(crate) fn compute_openssh_sha256_fingerprint(key_blob: &[u8]) -> String {
    let digest = Sha256::digest(key_blob);
    format!("SHA256:{}", BASE64_NO_PAD.encode(digest))
}

pub(crate) fn parse_ssh_keyscan_output(stdout: &str, lookup_host: &str) -> Vec<ScannedHostKey> {
    let mut seen = BTreeSet::new();
    let mut keys = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(_host_field) = parts.next() else {
            continue;
        };
        let Some(algorithm) = parts.next() else {
            continue;
        };
        let Some(key_b64) = parts.next() else {
            continue;
        };
        if !is_safe_key_algorithm(algorithm) {
            continue;
        }
        let Ok(blob) = BASE64.decode(key_b64) else {
            continue;
        };
        if blob.is_empty() {
            continue;
        }
        let fingerprint_sha256 = compute_openssh_sha256_fingerprint(&blob);
        if seen.insert((algorithm.to_string(), fingerprint_sha256.clone())) {
            keys.push(ScannedHostKey {
                canonical_line: format!("{lookup_host} {algorithm} {key_b64}"),
                algorithm: algorithm.to_string(),
                fingerprint_sha256,
            });
        }
    }
    keys.sort_by(|a, b| {
        a.algorithm
            .cmp(&b.algorithm)
            .then_with(|| a.fingerprint_sha256.cmp(&b.fingerprint_sha256))
    });
    keys
}

fn scanned_to_fingerprints(keys: &[ScannedHostKey]) -> Vec<SshHostKeyFingerprint> {
    keys.iter()
        .map(|k| SshHostKeyFingerprint {
            algorithm: k.algorithm.clone(),
            fingerprint_sha256: k.fingerprint_sha256.clone(),
        })
        .collect()
}

pub(crate) fn normalize_expected_fingerprints(fingerprints: &[String]) -> BTreeSet<String> {
    fingerprints
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub(crate) fn validate_and_verify_confirmation(
    scanned: &[ScannedHostKey],
    confirmation: Option<&SshHostKeyConfirmation>,
) -> Result<Vec<ScannedHostKey>, HostKeyTrustError> {
    if scanned.is_empty() {
        return Err(HostKeyTrustError::ProbeFailed(
            "无法获取远端主机指纹，请检查主机地址、端口、网络及本机 OpenSSH 客户端后重试。"
                .to_string(),
        ));
    }
    let Some(confirm) = confirmation else {
        return Err(HostKeyTrustError::ConfirmationRequired);
    };
    if !confirm.confirmed {
        return Err(HostKeyTrustError::ConfirmationRequired);
    }
    let expected = normalize_expected_fingerprints(&confirm.expected_fingerprints);
    if expected.is_empty() {
        return Err(HostKeyTrustError::ConfirmationRequired);
    }
    let actual: BTreeSet<String> = scanned
        .iter()
        .map(|k| k.fingerprint_sha256.clone())
        .collect();
    if expected != actual {
        return Err(HostKeyTrustError::FingerprintMismatch);
    }
    Ok(scanned.to_vec())
}

fn split_ssh_config_tokens(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = value.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut token = String::new();
            for ch in chars.by_ref() {
                if ch == '"' {
                    break;
                }
                token.push(ch);
            }
            if !token.is_empty() {
                out.push(token);
            }
        } else {
            let mut token = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() {
                    break;
                }
                token.push(ch);
                chars.next();
            }
            if !token.is_empty() {
                out.push(token);
            }
        }
    }
    out
}

fn normalize_known_hosts_path(raw: &str, home: &Path) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Some(sub) = trimmed.strip_prefix("~/") {
        return Some(home.join(sub));
    }
    #[cfg(target_os = "windows")]
    {
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b'/'
        {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            let rest = trimmed[3..].replace('/', "\\");
            return Some(PathBuf::from(format!("{drive}:\\{rest}")));
        }
    }
    Some(PathBuf::from(trimmed))
}

pub(crate) fn parse_ssh_g_output(
    stdout: &str,
    fallback_host: &str,
    fallback_port: Option<u16>,
    home: &Path,
) -> ResolvedSshEndpoint {
    let mut hostname: Option<String> = None;
    let mut host_key_alias: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut known_hosts_paths: Vec<PathBuf> = Vec::new();

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        let Some((key, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "hostname" if !value.is_empty() && is_safe_host_token(value) => {
                hostname = Some(value.to_string());
            }
            "hostkeyalias"
                if !value.is_empty()
                    && !value.eq_ignore_ascii_case("none")
                    && is_safe_host_token(value) =>
            {
                host_key_alias = Some(value.to_string());
            }
            "port" => {
                if let Ok(parsed) = value.parse::<u16>() {
                    if parsed > 0 {
                        port = Some(parsed);
                    }
                }
            }
            "userknownhostsfile" => {
                for token in split_ssh_config_tokens(value) {
                    if let Some(p) = normalize_known_hosts_path(&token, home) {
                        if !known_hosts_paths.contains(&p) {
                            known_hosts_paths.push(p);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let connect_host = hostname.unwrap_or_else(|| fallback_host.to_string());
    let effective_port = fallback_port.or(port).unwrap_or(22);
    let lookup_host = match host_key_alias {
        Some(alias) => alias,
        None => format_known_hosts_lookup(&connect_host, Some(effective_port)),
    };

    if known_hosts_paths.is_empty() {
        let ssh_dir = home.join(".ssh");
        known_hosts_paths.push(ssh_dir.join("known_hosts"));
        known_hosts_paths.push(ssh_dir.join("known_hosts2"));
    }

    ResolvedSshEndpoint {
        connect_host,
        lookup_host,
        port: effective_port,
        known_hosts_paths,
    }
}

pub(crate) trait HostKeyCommandRunner {
    fn resolve_ssh_config(&self, target: &ValidatedSshTarget) -> Option<String>;
    fn known_hosts_file_exists(&self, path: &Path) -> bool;
    fn ssh_keygen_find(
        &self,
        lookup_host: &str,
        known_hosts: &Path,
    ) -> Result<(i32, String), String>;
    fn ssh_keyscan(&self, host: &str, port: u16) -> Result<(i32, String, String), String>;
}

struct SystemHostKeyRunner;

impl HostKeyCommandRunner for SystemHostKeyRunner {
    fn resolve_ssh_config(&self, target: &ValidatedSshTarget) -> Option<String> {
        let mut cmd = Command::new("ssh");
        configure_background_command(&mut cmd);
        cmd.arg("-G");
        if let Some(port) = target.port {
            cmd.arg("-p").arg(port.to_string());
        }
        if let Some(identity) = target.identity_file.as_deref() {
            cmd.arg("-i").arg(identity);
        }
        cmd.arg("--")
            .arg(&target.destination)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let output = cmd.output().ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).to_string())
    }

    fn known_hosts_file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn ssh_keygen_find(
        &self,
        lookup_host: &str,
        known_hosts: &Path,
    ) -> Result<(i32, String), String> {
        let mut cmd = Command::new("ssh-keygen");
        configure_background_command(&mut cmd);
        cmd.arg("-F")
            .arg(lookup_host)
            .arg("-f")
            .arg(known_hosts)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let output = cmd
            .output()
            .map_err(|_| "无法启动本机 ssh-keygen，请确认已安装 OpenSSH 客户端。".to_string())?;
        let code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        Ok((code, stdout))
    }

    fn ssh_keyscan(&self, host: &str, port: u16) -> Result<(i32, String, String), String> {
        if !is_safe_host_token(host) {
            return Err("SSH 主机名包含不允许的字符或以 '-' 开头。".to_string());
        }
        let scan_host = strip_ipv6_brackets(host);
        let mut cmd = Command::new("ssh-keyscan");
        configure_background_command(&mut cmd);
        cmd.arg("-T")
            .arg(SSH_KEYSCAN_TIMEOUT_SECS.to_string())
            .arg("-p")
            .arg(port.to_string())
            .arg("--")
            .arg(scan_host)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|_| "无法启动本机 ssh-keyscan，请确认已安装 OpenSSH 客户端。".to_string())?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let deadline = Instant::now() + SSH_KEYSCAN_WALL_TIMEOUT;

        let (code, stdout, stderr) = std::thread::scope(|s| {
            let out_reader = s.spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut pipe) = stdout_pipe {
                    let _ = pipe.read_to_end(&mut buf);
                }
                buf
            });
            let err_reader = s.spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut pipe) = stderr_pipe {
                    let _ = pipe.read_to_end(&mut buf);
                }
                buf
            });

            let status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Ok(st),
                    Ok(None) if Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err(
                            "获取远端主机指纹超时，请检查主机地址、端口或网络后重试。".to_string()
                        );
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err("等待 ssh-keyscan 执行失败。".to_string());
                    }
                }
            };

            let out_buf = out_reader.join().unwrap_or_default();
            let err_buf = err_reader.join().unwrap_or_default();
            match status {
                Ok(st) => (
                    Ok(st.code().unwrap_or(-1)),
                    String::from_utf8_lossy(&out_buf).to_string(),
                    String::from_utf8_lossy(&err_buf).to_string(),
                ),
                Err(msg) => (Err(msg), String::new(), String::new()),
            }
        });

        let code = code?;
        Ok((code, stdout, stderr))
    }
}

pub(crate) enum HostKeyProbeDetail {
    Known {
        endpoint: ResolvedSshEndpoint,
    },
    UnknownFirstTime {
        endpoint: ResolvedSshEndpoint,
        keys: Vec<ScannedHostKey>,
    },
    ProbeFailed {
        lookup_host: String,
        message: String,
    },
}

impl HostKeyProbeDetail {
    pub(crate) fn into_check(self) -> SshHostKeyCheck {
        match self {
            Self::Known { endpoint } => SshHostKeyCheck {
                status: SshHostKeyTrustStatus::Known,
                lookup_host: endpoint.lookup_host,
                fingerprints: Vec::new(),
                message: None,
            },
            Self::UnknownFirstTime { endpoint, keys } => SshHostKeyCheck {
                status: SshHostKeyTrustStatus::UnknownFirstTime,
                lookup_host: endpoint.lookup_host,
                fingerprints: scanned_to_fingerprints(&keys),
                message: None,
            },
            Self::ProbeFailed {
                lookup_host,
                message,
            } => SshHostKeyCheck {
                status: SshHostKeyTrustStatus::ProbeFailed,
                lookup_host,
                fingerprints: Vec::new(),
                message: Some(message),
            },
        }
    }
}

pub(crate) fn resolve_ssh_endpoint(
    target: &ValidatedSshTarget,
    home: &Path,
    runner: &dyn HostKeyCommandRunner,
) -> ResolvedSshEndpoint {
    let fallback_host = extract_target_host(&target.destination);
    match runner.resolve_ssh_config(target) {
        Some(cfg_out) => parse_ssh_g_output(&cfg_out, fallback_host, target.port, home),
        None => {
            let ssh_dir = home.join(".ssh");
            ResolvedSshEndpoint {
                connect_host: fallback_host.to_string(),
                lookup_host: format_known_hosts_lookup(fallback_host, target.port),
                port: target.port.unwrap_or(22),
                known_hosts_paths: vec![ssh_dir.join("known_hosts"), ssh_dir.join("known_hosts2")],
            }
        }
    }
}

pub(crate) fn probe_ssh_host_key_with_runner(
    target: &ValidatedSshTarget,
    home: &Path,
    runner: &dyn HostKeyCommandRunner,
) -> HostKeyProbeDetail {
    let endpoint = resolve_ssh_endpoint(target, home, runner);
    if !is_safe_host_token(&endpoint.connect_host)
        || !is_safe_lookup_host_token(&endpoint.lookup_host)
    {
        return HostKeyProbeDetail::ProbeFailed {
            lookup_host: endpoint.lookup_host,
            message: "SSH 主机名包含不允许的字符或以 '-' 开头。".to_string(),
        };
    }

    for kh_path in &endpoint.known_hosts_paths {
        if !runner.known_hosts_file_exists(kh_path) {
            continue;
        }
        match runner.ssh_keygen_find(&endpoint.lookup_host, kh_path) {
            Ok((0, stdout)) if stdout.lines().any(|l| !l.trim().is_empty()) => {
                return HostKeyProbeDetail::Known { endpoint };
            }
            Ok((0, _)) | Ok((1, _)) => continue,
            Ok(_) | Err(_) => {
                return HostKeyProbeDetail::ProbeFailed {
                    lookup_host: endpoint.lookup_host,
                    message:
                        "未能核对本机 known_hosts 记录，请检查本机 OpenSSH 客户端及权限后重试。"
                            .to_string(),
                };
            }
        }
    }

    // Host is not yet in any known_hosts file: run bounded read-only ssh-keyscan
    // without mutating known_hosts.
    match runner.ssh_keyscan(&endpoint.connect_host, endpoint.port) {
        Ok((_code, stdout, _stderr)) => {
            let keys = parse_ssh_keyscan_output(&stdout, &endpoint.lookup_host);
            if keys.is_empty() {
                return HostKeyProbeDetail::ProbeFailed {
                    lookup_host: endpoint.lookup_host,
                    message: "无法连接远端主机获取公钥指纹，请检查主机地址、端口或网络后重试。"
                        .to_string(),
                };
            }
            HostKeyProbeDetail::UnknownFirstTime { endpoint, keys }
        }
        Err(_) => HostKeyProbeDetail::ProbeFailed {
            lookup_host: endpoint.lookup_host,
            message:
                "无法获取远端主机指纹，请检查主机地址、端口、网络及本机 OpenSSH 客户端后重试。"
                    .to_string(),
        },
    }
}

pub fn check_ssh_host_key(target: &ValidatedSshTarget) -> SshHostKeyCheck {
    let home = crate::config::get_home_dir();
    probe_ssh_host_key_with_runner(target, &home, &SystemHostKeyRunner).into_check()
}

fn write_private_temp_known_hosts(
    keys: &[ScannedHostKey],
) -> Result<tempfile::NamedTempFile, String> {
    let mut temp =
        tempfile::NamedTempFile::new().map_err(|_| "无法创建临时主机指纹校验文件。".to_string())?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o600));
    }
    let mut content = String::new();
    for key in keys {
        content.push_str(&key.canonical_line);
        content.push('\n');
    }
    temp.write_all(content.as_bytes())
        .map_err(|_| "无法写入临时主机指纹校验文件。".to_string())?;
    temp.flush()
        .map_err(|_| "无法刷新临时主机指纹校验文件。".to_string())?;
    Ok(temp)
}

fn persist_verified_known_hosts(
    known_hosts_path: &Path,
    keys: &[ScannedHostKey],
) -> Result<(), String> {
    if keys.is_empty() {
        return Ok(());
    }
    if let Some(parent) = known_hosts_path.parent() {
        if let Ok(meta) = fs::symlink_metadata(parent) {
            if meta.file_type().is_symlink() {
                return Err(
                    "未能保存已确认的主机指纹（known_hosts 目录存在符号链接）。".to_string()
                );
            }
        } else {
            fs::create_dir_all(parent).map_err(|_| {
                "远端主机指纹已确认，但未能创建 ~/.ssh 目录，下次连接可能需重新核对。".to_string()
            })?;
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
    }

    let existing = match fs::symlink_metadata(known_hosts_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(
                    "未能保存已确认的主机指纹（known_hosts 存在符号链接或不可写）。".to_string(),
                );
            }
            fs::read_to_string(known_hosts_path).map_err(|_| {
                "远端主机指纹已确认，但未能读取本机 known_hosts，下次连接可能需重新核对。"
                    .to_string()
            })?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => {
            return Err(
                "远端主机指纹已确认，但未能检查本机 known_hosts，下次连接可能需重新核对。"
                    .to_string(),
            );
        }
    };

    let existing_lines: HashSet<&str> = existing.lines().map(str::trim).collect();
    let mut merged = existing.clone();
    let mut changed = false;
    for key in keys {
        let trimmed = key.canonical_line.trim();
        if !trimmed.is_empty() && !existing_lines.contains(trimmed) {
            if !merged.is_empty() && !merged.ends_with('\n') {
                merged.push('\n');
            }
            merged.push_str(trimmed);
            merged.push('\n');
            changed = true;
        }
    }
    if changed {
        crate::config::atomic_write_private(known_hosts_path, merged.as_bytes()).map_err(|_| {
            "远端主机指纹已确认，但未能写入本机 known_hosts，下次连接可能需重新核对。".to_string()
        })?;
    }
    Ok(())
}

pub(crate) enum PreparedHostTrust {
    Known,
    PinnedNewHost {
        known_hosts_path: PathBuf,
        keys: Vec<ScannedHostKey>,
        temp_known_hosts: tempfile::NamedTempFile,
    },
}

pub(crate) fn verify_and_prepare_host_trust_with_runner(
    target: &ValidatedSshTarget,
    home: &Path,
    runner: &dyn HostKeyCommandRunner,
    confirmation: Option<&SshHostKeyConfirmation>,
) -> Result<PreparedHostTrust, HostKeyTrustError> {
    match probe_ssh_host_key_with_runner(target, home, runner) {
        HostKeyProbeDetail::Known { .. } => Ok(PreparedHostTrust::Known),
        HostKeyProbeDetail::UnknownFirstTime { endpoint, keys } => {
            let verified = validate_and_verify_confirmation(&keys, confirmation)?;
            let temp_known_hosts = write_private_temp_known_hosts(&verified)
                .map_err(HostKeyTrustError::ProbeFailed)?;
            let known_hosts_path = endpoint
                .known_hosts_paths
                .into_iter()
                .next()
                .unwrap_or_else(|| home.join(".ssh").join("known_hosts"));
            Ok(PreparedHostTrust::PinnedNewHost {
                known_hosts_path,
                keys: verified,
                temp_known_hosts,
            })
        }
        HostKeyProbeDetail::ProbeFailed { message, .. } => {
            Err(HostKeyTrustError::ProbeFailed(message))
        }
    }
}

fn run_ssh_stdin(
    target: &ValidatedSshTarget,
    script: &str,
    pinned_known_hosts: Option<&Path>,
) -> Result<(i32, String, String), String> {
    let mut cmd = build_base_ssh_command(target, pinned_known_hosts);
    cmd.arg("sh -s")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动本机 ssh 命令（请确认已安装 OpenSSH）：{e}"))?;
    let mut stdin = child.stdin.take();

    // Write stdin on a dedicated scoped thread while the main thread drains
    // stdout/stderr via `wait_with_output()`, preventing bidirectional pipe deadlocks
    // on large multi-file pushes.
    let (write_res, output_res) = std::thread::scope(|s| {
        let writer = s.spawn(move || -> Result<(), String> {
            if let Some(mut pipe) = stdin.take() {
                pipe.write_all(script.as_bytes())
                    .map_err(|e| format!("通过 SSH 发送数据失败：{e}"))?;
            }
            Ok(())
        });
        let output = child
            .wait_with_output()
            .map_err(|e| format!("等待 SSH 执行完成失败：{e}"));
        let write = writer
            .join()
            .unwrap_or_else(|_| Err("SSH 写入线程意外中止".to_string()));
        (write, output)
    });

    let output = output_res?;
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if code == 0 {
        write_res?;
    }
    Ok((code, stdout, stderr))
}

fn encode_base64_wrapped(bytes: &[u8]) -> String {
    let raw = BASE64.encode(bytes);
    if raw.len() <= 76 {
        return raw;
    }
    let mut out = String::with_capacity(raw.len() + raw.len() / 76 + 1);
    for (idx, chunk) in raw.as_bytes().chunks(76).enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if let Ok(s) = std::str::from_utf8(chunk) {
            out.push_str(s);
        }
    }
    out
}

fn single_quote_posix(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

fn shell_target_root_expr(target_root: Option<&str>) -> String {
    match target_root {
        None => "\"$HOME\"".to_string(),
        Some(raw) => {
            if let Some(sub) = raw.strip_prefix("~/") {
                format!("\"$HOME\"/{}", single_quote_posix(sub))
            } else {
                single_quote_posix(raw)
            }
        }
    }
}

pub(crate) fn build_probe_existing_script(rel_paths: &[&str], target_root: Option<&str>) -> String {
    let root_expr = shell_target_root_expr(target_root);
    let mut script =
        format!("set -e\nTARGET_ROOT={root_expr}\nprintf 'FY_HOME:%s\\n' \"$TARGET_ROOT\"\n");
    for rel in rel_paths {
        let quoted = single_quote_posix(rel);
        script.push_str(&format!(
            "if [ -e \"$TARGET_ROOT/\"{} ]; then printf 'FY_EXISTS:%s\\n' {}; fi\n",
            quoted, quoted
        ));
    }
    script
}

pub(crate) fn parse_probe_output(stdout: &str) -> (Option<String>, HashSet<String>) {
    let mut home = None;
    let mut existing = HashSet::new();
    for line in stdout.lines() {
        if let Some(h) = line.strip_prefix("FY_HOME:") {
            home = Some(h.trim().to_string());
        } else if let Some(p) = line.strip_prefix("FY_EXISTS:") {
            existing.insert(p.trim().to_string());
        }
    }
    (home, existing)
}

pub fn test_ssh_connection(target: &ValidatedSshTarget) -> SshConnectionTestResult {
    let probe_script = r#"
set -e
if ! command -v base64 >/dev/null 2>&1; then
  printf 'FY_SSH_NO_BASE64\n'
  exit 2
fi
printf 'FY_SSH_OK:%s\n' "$HOME"
"#;
    connection_result(run_ssh_stdin(target, probe_script, None))
}

pub fn test_ssh_target_with_host_key(target: &ValidatedSshTarget) -> SshConnectionTestResult {
    let host_key = check_ssh_host_key(target);
    match host_key.status {
        SshHostKeyTrustStatus::Known => {
            let mut result = test_ssh_connection(target);
            result.host_key = Some(host_key);
            result
        }
        SshHostKeyTrustStatus::UnknownFirstTime => SshConnectionTestResult {
            ok: false,
            remote_home: None,
            reason: Some(SshFailureReason::HostKeyConfirmationRequired),
            message: SshFailureReason::HostKeyConfirmationRequired
                .message()
                .into(),
            host_key: Some(host_key),
        },
        SshHostKeyTrustStatus::ProbeFailed => SshConnectionTestResult {
            ok: false,
            remote_home: None,
            reason: Some(SshFailureReason::HostKeyVerificationFailed),
            message: host_key
                .message
                .clone()
                .unwrap_or_else(|| SshFailureReason::HostKeyVerificationFailed.message().into()),
            host_key: Some(host_key),
        },
    }
}

fn connection_result(result: Result<(i32, String, String), String>) -> SshConnectionTestResult {
    let reason = match result {
        Ok((0, stdout, _)) => {
            if let Some(home) = stdout
                .lines()
                .find_map(|line| line.strip_prefix("FY_SSH_OK:"))
                .map(str::trim)
                .filter(|s| s.starts_with('/') && !s.chars().any(char::is_control))
            {
                return SshConnectionTestResult {
                    ok: true,
                    remote_home: Some(home.to_owned()),
                    reason: None,
                    message: "SSH 已连接，可以向远端写入配置。".into(),
                    host_key: None,
                };
            }
            SshFailureReason::ConnectionFailed
        }
        Ok((2, stdout, _)) if stdout.lines().any(|line| line.trim() == "FY_SSH_NO_BASE64") => {
            SshFailureReason::RemotePrerequisiteMissing
        }
        Ok((code, _, stderr)) => SshFailureReason::from_exit(code, &stderr),
        Err(_) => SshFailureReason::ConnectionFailed,
    };
    SshConnectionTestResult {
        ok: false,
        remote_home: None,
        reason: Some(reason),
        message: reason.message().into(),
        host_key: None,
    }
}

/// Checks which candidate relative paths already exist under the effective target root.
pub fn probe_remote_existing_paths_at(
    target: &ValidatedSshTarget,
    rel_paths: &[&str],
    target_root: Option<&str>,
) -> Result<(Option<String>, HashSet<String>), String> {
    let script = build_probe_existing_script(rel_paths, target_root);
    let (code, stdout, stderr) = run_ssh_stdin(target, &script, None)?;
    if code != 0 {
        return Err(SshFailureReason::from_exit(code, &stderr).message().into());
    }

    Ok(parse_probe_output(&stdout))
}

/// Builds the zero-dependency POSIX shell script streamed over remote shell stdin.
///
/// Security invariants:
/// - `umask 077` is enabled before creating backups or temp files so secret-bearing
///   payloads are NEVER world- or group-readable even for a millisecond.
/// - Refuses to overwrite remote symlinks (`-L`) or directories (`-d`).
/// - Wraps base64 lines at 76 columns to stay strictly within POSIX `LINE_MAX`.
/// - Rolls back prior files in the batch from `$BACKUP_DIR` if any later file fails.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_atomic_push_script(backup_stamp: &str, files: &[RenderedRemoteFile]) -> String {
    build_atomic_push_script_at(".fyagent-remote-backups", backup_stamp, None, files)
}

pub(crate) fn build_atomic_push_script_at(
    backup_dir_name: &str,
    backup_stamp: &str,
    target_root: Option<&str>,
    files: &[RenderedRemoteFile],
) -> String {
    let root_expr = shell_target_root_expr(target_root);
    let mut script = format!(
        "set -eu\n\
         umask 077\n\
         if printf 'QQ==' | base64 -d >/dev/null 2>&1; then\n\
           fy_b64() {{ base64 -d; }}\n\
         elif printf 'QQ==' | base64 -D >/dev/null 2>&1; then\n\
           fy_b64() {{ base64 -D; }}\n\
         else\n\
           printf 'FY_ERR_NO_B64\\n'\n\
           exit 1\n\
         fi\n\
         TARGET_ROOT={root_expr}\n\
         mkdir -p \"$TARGET_ROOT\"\n\
         BACKUP_DIR=\"$HOME/{backup_dir_name}/{backup_stamp}\"\n\
         mkdir -p \"$BACKUP_DIR\"\n\
         chmod 700 \"$BACKUP_DIR\"\n\
         printf 'FY_BACKUP:%s\\n' \"$BACKUP_DIR\"\n\
         CREATED_LOG=\"$BACKUP_DIR/.fy_created.log\"\n\
         UPDATED_LOG=\"$BACKUP_DIR/.fy_updated.log\"\n\
         : > \"$CREATED_LOG\"\n\
         : > \"$UPDATED_LOG\"\n\
         fy_rollback() {{\n\
           if [ -f \"$UPDATED_LOG\" ]; then\n\
             while IFS= read -r _r; do\n\
               [ -n \"$_r\" ] && [ -f \"$BACKUP_DIR/$_r\" ] && cp -p \"$BACKUP_DIR/$_r\" \"$TARGET_ROOT/$_r\" || true\n\
             done < \"$UPDATED_LOG\"\n\
           fi\n\
           if [ -f \"$CREATED_LOG\" ]; then\n\
             while IFS= read -r _r; do\n\
               [ -n \"$_r\" ] && rm -f \"$TARGET_ROOT/$_r\" || true\n\
             done < \"$CREATED_LOG\"\n\
           fi\n\
         }}\n"
    );

    for (idx, file) in files.iter().enumerate() {
        let rel_q = single_quote_posix(&file.remote_rel_path);
        let b64 = encode_base64_wrapped(file.content.as_slice());
        let marker = format!("FY_EOF_{idx}_{backup_stamp}");

        script.push_str(&format!(
            "REL={rel_q}\n\
             DEST=\"$TARGET_ROOT/$REL\"\n\
             DIR=\"$(dirname \"$DEST\")\"\n\
             if [ -L \"$DIR\" ] || [ -L \"$DEST\" ] || [ -d \"$DEST\" ]; then\n\
               printf 'FY_ERR:%s\\n' \"$REL\"\n\
               printf 'Refusing to overwrite symlink or directory: %s\\n' \"$REL\" >&2\n\
               fy_rollback\n\
               exit 1\n\
             fi\n\
             mkdir -p \"$DIR\"\n\
             ACTION=\"created\"\n\
             if [ -f \"$DEST\" ]; then\n\
               ACTION=\"updated\"\n\
               BK_DEST=\"$BACKUP_DIR/$REL\"\n\
               mkdir -p \"$(dirname \"$BK_DEST\")\"\n\
               cp -p \"$DEST\" \"$BK_DEST\"\n\
             fi\n\
             TMP=\"$DEST.fyagent.tmp.$$\"\n\
             rm -f \"$TMP\"\n\
             if fy_b64 > \"$TMP\" <<'{marker}'\n\
{b64}\n\
{marker}\n\
             then\n\
               chmod {mode} \"$TMP\"\n\
               mv -f \"$TMP\" \"$DEST\"\n\
               if [ \"$ACTION\" = \"updated\" ]; then\n\
                 printf '%s\\n' \"$REL\" >> \"$UPDATED_LOG\"\n\
               else\n\
                 printf '%s\\n' \"$REL\" >> \"$CREATED_LOG\"\n\
               fi\n\
               printf 'FY_OK:%s:%s\\n' \"$ACTION\" \"$REL\"\n\
             else\n\
               rm -f \"$TMP\"\n\
               printf 'FY_ERR:%s\\n' \"$REL\"\n\
               fy_rollback\n\
               exit 1\n\
             fi\n",
            rel_q = rel_q,
            mode = file.mode,
            marker = marker,
            b64 = b64,
        ));
    }

    script
}

pub(crate) fn parse_push_apply_output(
    code: i32,
    stdout: &str,
    stderr: &str,
    fallback_backup_dir: String,
    display_prefix: &str,
    files: &[RenderedRemoteFile],
    warnings: Vec<String>,
) -> RemotePushApplyResult {
    let mut backup_dir = fallback_backup_dir;
    let mut status_map = std::collections::HashMap::<String, (bool, String)>::new();

    for line in stdout.lines() {
        if let Some(dir) = line.strip_prefix("FY_BACKUP:") {
            backup_dir = dir.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("FY_OK:") {
            if let Some((action, rel)) = rest.split_once(':') {
                status_map.insert(rel.to_string(), (true, action.to_string()));
            }
        } else if let Some(rel) = line.strip_prefix("FY_ERR:") {
            status_map.insert(rel.trim().to_string(), (false, "failed".to_string()));
        }
    }

    let err_hint = stderr
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("远端写入中断");

    let outcomes: Vec<RemotePushFileOutcome> = files
        .iter()
        .map(|f| match status_map.get(&f.remote_rel_path) {
            Some((true, action)) => RemotePushFileOutcome {
                remote_path: format!("{display_prefix}{}", f.remote_rel_path),
                ok: true,
                action: action.clone(),
                message: if action == "updated" {
                    "已备份原文件并更新生效".to_string()
                } else {
                    "已创建并生效".to_string()
                },
            },
            _ => RemotePushFileOutcome {
                remote_path: format!("{display_prefix}{}", f.remote_rel_path),
                ok: false,
                action: "failed".to_string(),
                message: err_hint.to_string(),
            },
        })
        .collect();

    let all_ok = code == 0 && outcomes.iter().all(|o| o.ok);
    RemotePushApplyResult {
        ok: all_ok,
        backup_dir,
        outcomes,
        warnings,
    }
}

pub fn apply_ssh_push_at_with_trust(
    target: &ValidatedSshTarget,
    target_root: Option<&str>,
    display_prefix: &str,
    files: &[RenderedRemoteFile],
    mut warnings: Vec<String>,
    confirmation: Option<&SshHostKeyConfirmation>,
) -> Result<RemotePushApplyResult, String> {
    if files.is_empty() {
        return Err(
            "当前没有可推送的配置文件，请先在本地配置至少 1 项模型、MCP、提示词或 Skills"
                .to_string(),
        );
    }
    let home = crate::config::get_home_dir();
    let prepared = verify_and_prepare_host_trust_with_runner(
        target,
        &home,
        &SystemHostKeyRunner,
        confirmation,
    )
    .map_err(|err| err.message().to_string())?;
    let pinned_path = match &prepared {
        PreparedHostTrust::Known => None,
        PreparedHostTrust::PinnedNewHost {
            temp_known_hosts, ..
        } => Some(temp_known_hosts.path()),
    };

    let backup_stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let script =
        build_atomic_push_script_at(".fyagent-remote-backups", &backup_stamp, target_root, files);
    let (code, stdout, stderr) = run_ssh_stdin(target, &script, pinned_path)?;
    let safe_hint = if code == 255 {
        SshFailureReason::from_exit(code, &stderr).message()
    } else {
        "远端写入未完成，请核对文件和备份后重试。"
    };
    let mut outcome = parse_push_apply_output(
        code,
        &stdout,
        safe_hint,
        format!("~/.fyagent-remote-backups/{backup_stamp}"),
        display_prefix,
        files,
        std::mem::take(&mut warnings),
    );
    if outcome.ok {
        if let PreparedHostTrust::PinnedNewHost {
            known_hosts_path,
            keys,
            ..
        } = &prepared
        {
            if let Err(err_msg) = persist_verified_known_hosts(known_hosts_path, keys) {
                outcome.warnings.push(err_msg);
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    #[test]
    fn review501_ssh_uses_bounded_reasons_without_exposing_diagnostics() {
        let cases = [
            (
                "ssh: connect to host private.example port 2022: Connection refused",
                "connection_refused",
            ),
            (
                "ssh: connect to host private.example port 2222: Connection timed out",
                "timeout",
            ),
            (
                "private@example: Permission denied (publickey).",
                "authentication_failed",
            ),
            (
                "Host key verification failed.",
                "host_key_verification_failed",
            ),
            (
                "ssh: Could not resolve hostname private.example",
                "connection_failed",
            ),
            ("", "connection_failed"),
        ];
        let actual: Vec<_> = cases
            .iter()
            .map(|(raw, _)| {
                let result =
                    connection_result(Ok((255, String::new(), format!("secret-canary\n{raw}"))));
                let encoded = serde_json::to_value(&result).unwrap();
                (
                    encoded["reason"].clone(),
                    result.message.contains("secret-canary"),
                )
            })
            .collect();
        let wanted: Vec<_> = cases
            .iter()
            .map(|(_, reason)| (serde_json::json!(reason), false))
            .collect();
        assert_eq!(actual, wanted);
    }

    #[test]
    fn review501_ssh_requires_handshake_and_never_echoes_local_errors() {
        let good = connection_result(Ok((0, "FY_SSH_OK:/Users/fixture".into(), String::new())));
        assert!(good.ok);
        assert!(serde_json::to_value(good).unwrap().get("reason").is_none());
        assert_eq!(
            connection_result(Ok((2, "FY_SSH_NO_BASE64".into(), String::new()))).reason,
            Some(SshFailureReason::RemotePrerequisiteMissing)
        );
        for result in [
            Ok((0, "banner".into(), String::new())),
            Ok((1, String::new(), "Permission denied (publickey)".into())),
            Err("private-canary".into()),
        ] {
            let failure = connection_result(result);
            assert_eq!(failure.reason, Some(SshFailureReason::ConnectionFailed));
            assert!(!failure.message.contains("private-canary"));
        }
    }

    #[test]
    fn atomic_push_script_encodes_secrets_in_heredoc_and_sets_600_mode() {
        let files = vec![RenderedRemoteFile {
            remote_rel_path: ".codex/auth.json".to_string(),
            category: RemoteFileCategory::ModelConfig,
            mode: "600",
            contains_secret: true,
            summary: "Codex API 凭据".to_string(),
            content: Zeroizing::new(br#"{"OPENAI_API_KEY":"sk-ssh-test"}"#.to_vec()),
        }];
        let script = build_atomic_push_script("20261119T140000Z", &files);
        assert!(script.contains("chmod 600"));
        assert!(script.contains("BACKUP_DIR=\"$HOME/.fyagent-remote-backups/20261119T140000Z\""));
        assert!(!script.contains("sk-ssh-test"));
        assert!(script.contains("mv -f \"$TMP\" \"$DEST\""));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn atomic_push_script_executes_cleanly_in_posix_sh_with_backup_and_600_mode() {
        let temp = tempfile::tempdir().expect("temp home");
        let existing_dir = temp.path().join(".codex");
        std::fs::create_dir_all(&existing_dir).unwrap();
        std::fs::write(
            existing_dir.join("auth.json"),
            r#"{"OPENAI_API_KEY":"old"}"#,
        )
        .unwrap();

        let files = vec![
            RenderedRemoteFile {
                remote_rel_path: ".codex/auth.json".to_string(),
                category: RemoteFileCategory::ModelConfig,
                mode: "600",
                contains_secret: true,
                summary: "Codex API 凭据".to_string(),
                content: Zeroizing::new(br#"{"OPENAI_API_KEY":"sk-new-value"}"#.to_vec()),
            },
            RenderedRemoteFile {
                remote_rel_path: ".claude/CLAUDE.md".to_string(),
                category: RemoteFileCategory::GlobalPrompt,
                mode: "644",
                contains_secret: false,
                summary: "Claude Code 全局提示词".to_string(),
                content: Zeroizing::new(b"# Global Rule\nUse clean Rust.\n".to_vec()),
            },
        ];

        let mut script = build_atomic_push_script("20261119T140000Z", &files);
        script.push_str("printf 'FY_MODE:%s\\n' \"$(stat -f '%Lp' \"$HOME/.codex/auth.json\")\"\n");
        let mut child = Command::new("sh")
            .arg("-s")
            .env("HOME", temp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("FY_OK:updated:.codex/auth.json"));
        assert!(stdout.contains("FY_OK:created:.claude/CLAUDE.md"));
        assert!(stdout.contains("FY_MODE:600"));

        let written = std::fs::read_to_string(temp.path().join(".codex/auth.json")).unwrap();
        assert_eq!(written, r#"{"OPENAI_API_KEY":"sk-new-value"}"#);

        let backup = std::fs::read_to_string(
            temp.path()
                .join(".fyagent-remote-backups/20261119T140000Z/.codex/auth.json"),
        )
        .unwrap();
        assert_eq!(backup, r#"{"OPENAI_API_KEY":"old"}"#);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn atomic_push_script_rejects_symlinks_and_rolls_back_earlier_files() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("temp home");
        let codex_dir = temp.path().join(".codex");
        let claude_dir = temp.path().join(".claude");
        std::fs::create_dir_all(&codex_dir).unwrap();
        std::fs::create_dir_all(&claude_dir).unwrap();
        std::fs::write(codex_dir.join("auth.json"), r#"{"OPENAI_API_KEY":"orig"}"#).unwrap();

        let outside = temp.path().join("outside-target.txt");
        std::fs::write(&outside, "DO_NOT_TOUCH").unwrap();
        symlink(&outside, claude_dir.join("CLAUDE.md")).unwrap();

        let files = vec![
            RenderedRemoteFile {
                remote_rel_path: ".codex/auth.json".to_string(),
                category: RemoteFileCategory::ModelConfig,
                mode: "600",
                contains_secret: true,
                summary: "Codex API 凭据".to_string(),
                content: Zeroizing::new(br#"{"OPENAI_API_KEY":"updated-before-fail"}"#.to_vec()),
            },
            RenderedRemoteFile {
                remote_rel_path: ".claude/CLAUDE.md".to_string(),
                category: RemoteFileCategory::GlobalPrompt,
                mode: "644",
                contains_secret: false,
                summary: "Claude Code 全局提示词".to_string(),
                content: Zeroizing::new(b"# Hijack attempt\n".to_vec()),
            },
        ];

        let script = build_atomic_push_script("20261119T140100Z", &files);
        assert!(script.contains("umask 077"));
        let mut child = Command::new("sh")
            .arg("-s")
            .env("HOME", temp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success(), "push over symlink must fail");

        // Outside symlink target MUST remain untouched.
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "DO_NOT_TOUCH");
        // Earlier updated file MUST be automatically rolled back to original contents!
        assert_eq!(
            std::fs::read_to_string(codex_dir.join("auth.json")).unwrap(),
            r#"{"OPENAI_API_KEY":"orig"}"#
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn real_loopback_sshd_agentless_push_e2e_verifies_backup_and_600_permissions() {
        use std::net::TcpListener;
        use std::path::Path;
        use std::time::Duration;

        if !Path::new("/usr/sbin/sshd").is_file() {
            return;
        }

        // Bind a random free loopback port and release it for sshd.
        let listener = TcpListener::bind("127.0.0.1:0").expect("pick free port");
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let temp = tempfile::tempdir().expect("sshd temp workspace");
        let remote_home = temp.path().join("remote_home");
        let local_home = temp.path().join("local_home");
        std::fs::create_dir_all(remote_home.join(".codex")).unwrap();
        std::fs::create_dir_all(local_home.join(".ssh")).unwrap();
        std::fs::write(
            remote_home.join(".codex/auth.json"),
            r#"{"OPENAI_API_KEY":"legacy-remote-key"}"#,
        )
        .unwrap();

        let host_key = temp.path().join("host_key");
        let client_key = temp.path().join("client_key");
        let auth_keys = temp.path().join("authorized_keys");
        for path in [&host_key, &client_key] {
            let status = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(path)
                .status()
                .expect("run ssh-keygen");
            assert!(status.success());
        }
        std::fs::copy(temp.path().join("client_key.pub"), &auth_keys).unwrap();

        let sshd_config = temp.path().join("sshd_config");
        std::fs::write(
            &sshd_config,
            format!(
                "ListenAddress 127.0.0.1:{port}\n\
                 HostKey {}\n\
                 AuthorizedKeysFile {}\n\
                 PidFile none\n\
                 MaxStartups 64:30:100\n\
                 PerSourcePenalties no\n\
                 StrictModes no\n\
                 UsePAM no\n\
                 PasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\n\
                 PubkeyAuthentication yes\n\
                 ForceCommand /usr/bin/env HOME={} /bin/sh -c \"$SSH_ORIGINAL_COMMAND\"\n",
                host_key.display(),
                auth_keys.display(),
                remote_home.display(),
            ),
        )
        .unwrap();

        struct ChildGuard(std::process::Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let _sshd = ChildGuard(
            Command::new("/usr/sbin/sshd")
                .args(["-D", "-e", "-f"])
                .arg(&sshd_config)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn ephemeral sshd"),
        );

        // Isolate client known_hosts inside local_home so real user ~/.ssh is untouched.
        let prev_home = std::env::var("HOME").ok();
        std::env::set_var("HOME", &local_home);
        struct RestoreHome(Option<String>);
        impl Drop for RestoreHome {
            fn drop(&mut self) {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
        let _restore = RestoreHome(prev_home);

        // Wait up to 2s for sshd to accept TCP connections.
        for _ in 0..20 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        let target = ValidatedSshTarget {
            destination: "127.0.0.1".to_string(),
            port: Some(port),
            identity_file: Some(client_key.to_string_lossy().to_string()),
        };

        // 1. Precheck first-time host: MUST report UnknownFirstTime with matching SHA-256 fingerprint
        //    and MUST NOT create or mutate known_hosts.
        let first_test = test_ssh_target_with_host_key(&target);
        assert!(!first_test.ok);
        assert_eq!(
            first_test.reason,
            Some(SshFailureReason::HostKeyConfirmationRequired)
        );
        let first_key_check = first_test.host_key.expect("host_key check");
        assert_eq!(
            first_key_check.status,
            SshHostKeyTrustStatus::UnknownFirstTime
        );
        assert_eq!(first_key_check.lookup_host, format!("[127.0.0.1]:{port}"));
        assert!(
            !local_home.join(".ssh/known_hosts").exists(),
            "precheck must not mutate known_hosts"
        );
        let expected_fps: Vec<String> = first_key_check
            .fingerprints
            .iter()
            .map(|f| f.fingerprint_sha256.clone())
            .collect();
        assert!(!expected_fps.is_empty());

        // Cross-check pure-Rust fingerprint against real `ssh-keygen -lf host_key.pub`.
        let keygen_fp_out = Command::new("ssh-keygen")
            .args(["-lf"])
            .arg(temp.path().join("host_key.pub"))
            .output()
            .expect("ssh-keygen -lf");
        let keygen_fp_str = String::from_utf8_lossy(&keygen_fp_out.stdout);
        assert!(
            expected_fps.iter().any(|fp| keygen_fp_str.contains(fp)),
            "expected fingerprint {:?} in {:?}",
            expected_fps,
            keygen_fp_str
        );

        let files = vec![
            RenderedRemoteFile {
                remote_rel_path: ".codex/auth.json".to_string(),
                category: RemoteFileCategory::ModelConfig,
                mode: "600",
                contains_secret: true,
                summary: "Codex API 凭据".to_string(),
                content: Zeroizing::new(br#"{"OPENAI_API_KEY":"sk-real-ssh-push"}"#.to_vec()),
            },
            RenderedRemoteFile {
                remote_rel_path: ".claude/settings.json".to_string(),
                category: RemoteFileCategory::ModelConfig,
                mode: "600",
                contains_secret: true,
                summary: "Claude Code 模型配置".to_string(),
                content: Zeroizing::new(
                    br#"{"env":{"ANTHROPIC_AUTH_TOKEN":"sk-real-ssh-push"}}"#.to_vec(),
                ),
            },
            RenderedRemoteFile {
                remote_rel_path: ".claude/CLAUDE.md".to_string(),
                category: RemoteFileCategory::GlobalPrompt,
                mode: "644",
                contains_secret: false,
                summary: "Claude Code 全局提示词".to_string(),
                content: Zeroizing::new(b"# Remote Rules\nShip clean code.\n".to_vec()),
            },
        ];

        // 2. Unconfirmed push and mismatched fingerprint MUST be rejected.
        assert!(
            apply_ssh_push_at_with_trust(&target, None, "~/", &files, Vec::new(), None).is_err()
        );
        let bad_confirm = SshHostKeyConfirmation {
            confirmed: true,
            expected_fingerprints: vec!["SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()],
        };
        assert!(apply_ssh_push_at_with_trust(
            &target,
            None,
            "~/",
            &files,
            Vec::new(),
            Some(&bad_confirm),
        )
        .is_err());
        assert!(
            !local_home.join(".ssh/known_hosts").exists(),
            "rejected push must not mutate known_hosts"
        );

        // 3. Confirmed push with matching fingerprint succeeds and persists known_hosts.
        let good_confirm = SshHostKeyConfirmation {
            confirmed: true,
            expected_fingerprints: expected_fps,
        };
        let applied = apply_ssh_push_at_with_trust(
            &target,
            None,
            "~/",
            &files,
            Vec::new(),
            Some(&good_confirm),
        )
        .expect("confirmed apply ssh push");
        if !applied.ok {
            let probe_keys =
                match probe_ssh_host_key_with_runner(&target, &local_home, &SystemHostKeyRunner) {
                    HostKeyProbeDetail::UnknownFirstTime { keys, .. } => keys,
                    _ => Vec::new(),
                };
            let tmp_kh = write_private_temp_known_hosts(&probe_keys).ok();
            let diag = run_ssh_stdin(&target, "true", tmp_kh.as_ref().map(|t| t.path()));
            panic!("apply failed: {:?} | ssh diag: {:?}", applied, diag);
        }
        assert_eq!(applied.outcomes.len(), 3);
        assert_eq!(applied.outcomes[0].action, "updated");
        assert_eq!(applied.outcomes[1].action, "created");
        assert_eq!(applied.outcomes[2].action, "created");

        // 4. Subsequent host key check, connectivity test, and remote probe are seamless (`Known`).
        let known_test = test_ssh_target_with_host_key(&target);
        assert!(known_test.ok, "ssh test failed: {:?}", known_test);
        assert_eq!(
            known_test.host_key.as_ref().map(|h| h.status),
            Some(SshHostKeyTrustStatus::Known)
        );
        assert_eq!(
            known_test.remote_home.as_deref(),
            Some(remote_home.to_string_lossy().as_ref())
        );

        let (_, existing) = probe_remote_existing_paths_at(
            &target,
            &[".codex/auth.json", ".claude/settings.json"],
            None,
        )
        .expect("probe remote paths");
        assert!(existing.contains(".codex/auth.json"));
        assert!(existing.contains(".claude/settings.json"));

        // 4. Verify real files & automatic backup landed on isolated remote_home!
        assert_eq!(
            std::fs::read_to_string(remote_home.join(".codex/auth.json")).unwrap(),
            r#"{"OPENAI_API_KEY":"sk-real-ssh-push"}"#
        );
        assert_eq!(
            std::fs::read_to_string(remote_home.join(".claude/CLAUDE.md")).unwrap(),
            "# Remote Rules\nShip clean code.\n"
        );
        let backup_auth = Path::new(&applied.backup_dir).join(".codex/auth.json");
        assert_eq!(
            std::fs::read_to_string(&backup_auth).expect("backup auth.json"),
            r#"{"OPENAI_API_KEY":"legacy-remote-key"}"#
        );
        let stat_out = Command::new("stat")
            .args(["-f", "%Lp"])
            .arg(remote_home.join(".claude/settings.json"))
            .output()
            .expect("stat remote secret file");
        assert_eq!(String::from_utf8_lossy(&stat_out.stdout).trim(), "600");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn atomic_push_script_supports_custom_target_root_and_backups() {
        let temp = tempfile::tempdir().expect("temp home");
        let existing_dir = temp.path().join("work-env").join(".claude-alt");
        std::fs::create_dir_all(&existing_dir).unwrap();
        std::fs::write(existing_dir.join("CLAUDE.md"), "# Old Rule\n").unwrap();

        let files = vec![RenderedRemoteFile {
            remote_rel_path: ".claude-alt/CLAUDE.md".to_string(),
            category: RemoteFileCategory::GlobalPrompt,
            mode: "644",
            contains_secret: false,
            summary: "Claude Code 全局提示词".to_string(),
            content: Zeroizing::new(b"# Custom Root Rule\n".to_vec()),
        }];

        let script = build_atomic_push_script_at(
            ".fyagent-remote-backups",
            "20261125T180500Z",
            Some("~/work-env"),
            &files,
        );
        let mut child = Command::new("sh")
            .arg("-s")
            .env("HOME", temp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(existing_dir.join("CLAUDE.md")).unwrap(),
            "# Custom Root Rule\n"
        );
        assert_eq!(
            std::fs::read_to_string(
                temp.path()
                    .join(".fyagent-remote-backups/20261125T180500Z/.claude-alt/CLAUDE.md")
            )
            .unwrap(),
            "# Old Rule\n"
        );
    }

    struct MockHostKeyRunner {
        ssh_g_output: Option<String>,
        existing_known_hosts: HashSet<PathBuf>,
        keygen_result: Result<(i32, String), String>,
        keyscan_result: Result<(i32, String, String), String>,
    }

    impl HostKeyCommandRunner for MockHostKeyRunner {
        fn resolve_ssh_config(&self, _target: &ValidatedSshTarget) -> Option<String> {
            self.ssh_g_output.clone()
        }

        fn known_hosts_file_exists(&self, path: &Path) -> bool {
            self.existing_known_hosts.contains(path)
        }

        fn ssh_keygen_find(
            &self,
            _lookup_host: &str,
            _known_hosts: &Path,
        ) -> Result<(i32, String), String> {
            self.keygen_result.clone()
        }

        fn ssh_keyscan(&self, _host: &str, _port: u16) -> Result<(i32, String, String), String> {
            self.keyscan_result.clone()
        }
    }

    fn fixture_ed25519_keyscan_line(host_label: &str, blob_bytes: &[u8]) -> (String, String) {
        let b64 = BASE64.encode(blob_bytes);
        let fp = compute_openssh_sha256_fingerprint(blob_bytes);
        (format!("{host_label} ssh-ed25519 {b64}"), fp)
    }

    #[test]
    fn formats_known_hosts_lookup_for_default_and_custom_ports() {
        assert_eq!(
            format_known_hosts_lookup("example.com", None),
            "example.com"
        );
        assert_eq!(
            format_known_hosts_lookup("example.com", Some(22)),
            "example.com"
        );
        assert_eq!(
            format_known_hosts_lookup("10.0.0.12", Some(2222)),
            "[10.0.0.12]:2222"
        );
        assert_eq!(format_known_hosts_lookup("[::1]", Some(2200)), "[::1]:2200");
        assert_eq!(format_known_hosts_lookup("[::1]", Some(22)), "::1");
    }

    #[test]
    fn ssh_command_never_downgrades_strict_host_key_checking() {
        let target = ValidatedSshTarget {
            destination: "alice@dev-box".to_string(),
            port: Some(2222),
            identity_file: None,
        };
        let cmd = build_base_ssh_command(&target, None);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_string()));
        assert!(!args.iter().any(|a| a.contains("accept-new")));
        assert!(!args.iter().any(|a| a == "StrictHostKeyChecking=no"));
        let sep_idx = args.iter().position(|a| a == "--").expect("-- terminator");
        assert_eq!(args[sep_idx + 1], "alice@dev-box");
    }

    #[test]
    fn host_key_probe_reports_known_host_without_keyscan() {
        let temp = tempfile::tempdir().unwrap();
        let kh = temp.path().join(".ssh").join("known_hosts");
        let mut existing = HashSet::new();
        existing.insert(kh.clone());
        let runner = MockHostKeyRunner {
            ssh_g_output: Some(
                "hostname 10.0.0.12\nport 2222\nuserknownhostsfile ~/.ssh/known_hosts\n".into(),
            ),
            existing_known_hosts: existing,
            keygen_result: Ok((0, "# Host [10.0.0.12]:2222 found: line 1\n|1|abc\n".into())),
            keyscan_result: Err("keyscan must not be called for known hosts".into()),
        };
        let target = ValidatedSshTarget {
            destination: "dev-box".to_string(),
            port: None,
            identity_file: None,
        };
        let detail = probe_ssh_host_key_with_runner(&target, temp.path(), &runner);
        let check = detail.into_check();
        assert_eq!(check.status, SshHostKeyTrustStatus::Known);
        assert_eq!(check.lookup_host, "[10.0.0.12]:2222");
        assert!(check.fingerprints.is_empty());
        assert!(matches!(
            verify_and_prepare_host_trust_with_runner(&target, temp.path(), &runner, None),
            Ok(PreparedHostTrust::Known)
        ));
    }

    #[test]
    fn host_key_probe_returns_unknown_first_time_and_enforces_confirmation() {
        let temp = tempfile::tempdir().unwrap();
        let (line1, fp1) = fixture_ed25519_keyscan_line("[10.0.0.12]:2222", b"fixture-key-blob-1");
        let (line2, fp2) = fixture_ed25519_keyscan_line("[10.0.0.12]:2222", b"fixture-key-blob-2");
        let stdout = format!("# comment\n{line2}\n{line1}\n{line1}\nmalformed line\n");
        let runner = MockHostKeyRunner {
            ssh_g_output: None,
            existing_known_hosts: HashSet::new(),
            keygen_result: Ok((1, String::new())),
            keyscan_result: Ok((0, stdout, String::new())),
        };
        let target = ValidatedSshTarget {
            destination: "alice@10.0.0.12".to_string(),
            port: Some(2222),
            identity_file: None,
        };

        let check = probe_ssh_host_key_with_runner(&target, temp.path(), &runner).into_check();
        assert_eq!(check.status, SshHostKeyTrustStatus::UnknownFirstTime);
        assert_eq!(check.lookup_host, "[10.0.0.12]:2222");
        assert_eq!(check.fingerprints.len(), 2);
        assert_eq!(check.fingerprints[0].fingerprint_sha256, fp1);
        assert_eq!(check.fingerprints[1].fingerprint_sha256, fp2);
        assert!(!temp.path().join(".ssh/known_hosts").exists());

        // Missing confirmation rejected.
        assert!(matches!(
            verify_and_prepare_host_trust_with_runner(&target, temp.path(), &runner, None),
            Err(HostKeyTrustError::ConfirmationRequired)
        ));
        // confirmed=false rejected.
        assert!(matches!(
            verify_and_prepare_host_trust_with_runner(
                &target,
                temp.path(),
                &runner,
                Some(&SshHostKeyConfirmation {
                    confirmed: false,
                    expected_fingerprints: vec![fp1.clone(), fp2.clone()],
                }),
            ),
            Err(HostKeyTrustError::ConfirmationRequired)
        ));
        // Partial / mismatched fingerprint rejected.
        assert!(matches!(
            verify_and_prepare_host_trust_with_runner(
                &target,
                temp.path(),
                &runner,
                Some(&SshHostKeyConfirmation {
                    confirmed: true,
                    expected_fingerprints: vec![fp1.clone()],
                }),
            ),
            Err(HostKeyTrustError::FingerprintMismatch)
        ));
        // Matching set (even reversed order / padded whitespace) succeeds with pinned temp file.
        let prepared = verify_and_prepare_host_trust_with_runner(
            &target,
            temp.path(),
            &runner,
            Some(&SshHostKeyConfirmation {
                confirmed: true,
                expected_fingerprints: vec![format!(" {fp2} "), fp1],
            }),
        )
        .expect("matching confirmation accepted");
        match prepared {
            PreparedHostTrust::PinnedNewHost {
                temp_known_hosts,
                keys,
                ..
            } => {
                assert_eq!(keys.len(), 2);
                let tmp_content = std::fs::read_to_string(temp_known_hosts.path()).unwrap();
                assert!(tmp_content.contains(&line1));
                assert!(tmp_content.contains(&line2));
            }
            PreparedHostTrust::Known => panic!("expected pinned new host"),
        }
        // Still must not mutate user known_hosts before push finishes.
        assert!(!temp.path().join(".ssh/known_hosts").exists());
    }

    #[test]
    fn host_key_probe_reports_probe_failed_on_empty_or_error_keyscan() {
        let temp = tempfile::tempdir().unwrap();
        let target = ValidatedSshTarget {
            destination: "offline.example".to_string(),
            port: Some(22),
            identity_file: None,
        };
        let empty_runner = MockHostKeyRunner {
            ssh_g_output: None,
            existing_known_hosts: HashSet::new(),
            keygen_result: Ok((1, String::new())),
            keyscan_result: Ok((1, String::new(), "connect failed".into())),
        };
        let check =
            probe_ssh_host_key_with_runner(&target, temp.path(), &empty_runner).into_check();
        assert_eq!(check.status, SshHostKeyTrustStatus::ProbeFailed);
        assert!(check.message.is_some());
        assert!(matches!(
            verify_and_prepare_host_trust_with_runner(&target, temp.path(), &empty_runner, None),
            Err(HostKeyTrustError::ProbeFailed(_))
        ));

        let mut existing = HashSet::new();
        existing.insert(temp.path().join(".ssh/known_hosts"));
        let keygen_err_runner = MockHostKeyRunner {
            ssh_g_output: None,
            existing_known_hosts: existing,
            keygen_result: Err("missing ssh-keygen".into()),
            keyscan_result: Err("should not run".into()),
        };
        let check2 =
            probe_ssh_host_key_with_runner(&target, temp.path(), &keygen_err_runner).into_check();
        assert_eq!(check2.status, SshHostKeyTrustStatus::ProbeFailed);
    }

    #[test]
    fn keyscan_parser_computes_exact_openssh_sha256_fingerprint_and_rejects_bad_lines() {
        let sample = b"hello-openssh-key-blob";
        let b64 = BASE64.encode(sample);
        let parsed = parse_ssh_keyscan_output(
            &format!(
                "# banner\n\
                 10.0.0.5 -bad-alg {b64}\n\
                 10.0.0.5 ssh-ed25519 not!!!base64\n\
                 10.0.0.5 ssh-ed25519 {b64}\n"
            ),
            "10.0.0.5",
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].algorithm, "ssh-ed25519");
        assert!(parsed[0].fingerprint_sha256.starts_with("SHA256:"));
        assert!(!parsed[0].fingerprint_sha256.ends_with('='));
    }

    #[test]
    fn parse_ssh_g_resolves_alias_port_hostkeyalias_and_guards_host_injection() {
        let temp = tempfile::tempdir().unwrap();
        let resolved = parse_ssh_g_output(
            "hostname -oProxyCommand=evil\nport 2202\nuserknownhostsfile ~/.ssh/custom_known_hosts none\n",
            "safe-alias",
            None,
            temp.path(),
        );
        assert_eq!(resolved.connect_host, "safe-alias");
        assert_eq!(resolved.port, 2202);
        assert_eq!(resolved.lookup_host, "[safe-alias]:2202");
        assert_eq!(
            resolved.known_hosts_paths,
            vec![temp.path().join(".ssh/custom_known_hosts")]
        );
    }

    #[test]
    fn persist_verified_known_hosts_writes_and_deduplicates() {
        let temp = tempfile::tempdir().unwrap();
        let kh = temp.path().join(".ssh").join("known_hosts");
        let (line1, fp1) = fixture_ed25519_keyscan_line("10.0.0.9", b"persist-blob-1");
        let keys = vec![ScannedHostKey {
            canonical_line: line1.clone(),
            algorithm: "ssh-ed25519".to_string(),
            fingerprint_sha256: fp1,
        }];
        persist_verified_known_hosts(&kh, &keys).expect("persist");
        persist_verified_known_hosts(&kh, &keys).expect("dedup persist");
        let content = std::fs::read_to_string(&kh).unwrap();
        assert_eq!(content.lines().count(), 1);
        assert_eq!(content.trim(), line1);
    }
}
