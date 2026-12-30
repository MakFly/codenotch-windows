//! Remote machines (Analytics over SSH): the status the engine publishes per machine and the
//! result of a connection test. The reading itself lives in `codenotch_analytics::remote`; the
//! machines are configured in `settings.remoteMachines` ([`crate::config::RemoteMachine`]).
//!
//! Messages are given in English and French here ([`RemoteErrorKind::message`]); they carry
//! no raw ssh output, no path and no host except where the template says `{host}` (the UI
//! fills it with [`crate::i18n::fill`]).

use serde::{Deserialize, Serialize};

use crate::i18n::Lang;

/// Where a machine's reading stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteState {
    /// Never read successfully, nothing running (also: disabled, or launch disabled).
    #[default]
    Never,
    /// A read is running. `more`: the previous round stopped at its time budget and the
    /// reading continues (first catch-up of a large history).
    Reading { more: bool },
    /// The last read worked.
    Ok,
    /// The last read failed ([`RemoteStatus::error`] says why); the figures already read stay.
    Failed,
}

/// Why a remote read failed. Classified from ssh's exit code and stderr (patterns that do not
/// depend on the locale) or from the answer; the raw text is never shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteErrorKind {
    /// No OpenSSH client (`%SystemRoot%\System32\OpenSSH\ssh.exe` nor `ssh` on PATH).
    SshMissing,
    /// The server refused the key, or the key needs a password or passphrase (BatchMode).
    AuthFailed,
    /// The server's host key is not in `known_hosts` yet.
    HostKeyUnknown,
    /// The server's host key differs from the one in `known_hosts`.
    HostKeyChanged,
    /// Name not resolved, connection refused / reset, network down or timed out.
    Unreachable,
    /// No `python3` 3.8+ on the server.
    PythonMissing,
    /// The server answered something CodeNotch does not understand (or too much).
    UnexpectedAnswer,
    /// `CODENOTCH_NO_SPAWN=1`: CodeNotch starts no program.
    SpawnDisabled,
    /// The `sshHost` is not valid (see `validate_ssh_host`).
    InvalidHost,
}

impl RemoteErrorKind {
    /// Every kind (tests, UI previews).
    pub const ALL: [RemoteErrorKind; 9] = [
        RemoteErrorKind::SshMissing,
        RemoteErrorKind::AuthFailed,
        RemoteErrorKind::HostKeyUnknown,
        RemoteErrorKind::HostKeyChanged,
        RemoteErrorKind::Unreachable,
        RemoteErrorKind::PythonMissing,
        RemoteErrorKind::UnexpectedAnswer,
        RemoteErrorKind::SpawnDisabled,
        RemoteErrorKind::InvalidHost,
    ];

    /// Stable id (`"hostKeyChanged"` …), as serialised.
    pub fn id(self) -> &'static str {
        match self {
            RemoteErrorKind::SshMissing => "sshMissing",
            RemoteErrorKind::AuthFailed => "authFailed",
            RemoteErrorKind::HostKeyUnknown => "hostKeyUnknown",
            RemoteErrorKind::HostKeyChanged => "hostKeyChanged",
            RemoteErrorKind::Unreachable => "unreachable",
            RemoteErrorKind::PythonMissing => "pythonMissing",
            RemoteErrorKind::UnexpectedAnswer => "unexpectedAnswer",
            RemoteErrorKind::SpawnDisabled => "spawnDisabled",
            RemoteErrorKind::InvalidHost => "invalidHost",
        }
    }

    /// What to tell the user. May contain `{host}` (fill it with the machine's `sshHost`).
    /// For a changed host key it never suggests bypassing the check.
    pub fn message(self, lang: Lang) -> &'static str {
        let (en, fr) = match self {
            RemoteErrorKind::SshMissing => (
                "The OpenSSH client is not installed. Add it in Windows Settings > System > Optional features.",
                "Le client OpenSSH n'est pas installé. Ajoutez-le dans Paramètres Windows > Système > Fonctionnalités facultatives.",
            ),
            RemoteErrorKind::AuthFailed => (
                "The server refused the SSH key, or the key needs a password or passphrase. CodeNotch only uses a key that works without typing anything (ssh-agent or a key without passphrase).",
                "Le serveur a refusé la clé SSH, ou la clé demande un mot de passe ou une phrase secrète. CodeNotch n'utilise qu'une clé qui fonctionne sans rien saisir (ssh-agent ou clé sans phrase secrète).",
            ),
            RemoteErrorKind::HostKeyUnknown => (
                "This server's host key is not known yet. Run ssh {host} once in a terminal to check and accept it.",
                "La clé d'hôte de ce serveur n'est pas encore connue. Lancez ssh {host} une fois dans un terminal pour la vérifier et l'accepter.",
            ),
            RemoteErrorKind::HostKeyChanged => (
                "This server's host key has changed since the last connection. It may be a reinstalled server or an attack: check with whoever runs it before connecting again.",
                "La clé d'hôte de ce serveur a changé depuis la dernière connexion. Il peut s'agir d'un serveur réinstallé ou d'une attaque : vérifiez auprès de son administrateur avant de vous reconnecter.",
            ),
            RemoteErrorKind::Unreachable => (
                "The server could not be reached (name, network or timeout).",
                "Le serveur est injoignable (nom, réseau ou délai dépassé).",
            ),
            RemoteErrorKind::PythonMissing => (
                "python3 (3.8 or later) was not found on the server.",
                "python3 (3.8 ou plus récent) est introuvable sur le serveur.",
            ),
            RemoteErrorKind::UnexpectedAnswer => (
                "The server sent an unexpected answer.",
                "Le serveur a envoyé une réponse inattendue.",
            ),
            RemoteErrorKind::SpawnDisabled => (
                "Starting programs is disabled (CODENOTCH_NO_SPAWN).",
                "Le lancement de programmes est désactivé (CODENOTCH_NO_SPAWN).",
            ),
            RemoteErrorKind::InvalidHost => (
                "This SSH host is not valid: use an alias from ~/.ssh/config or user@host.",
                "Cet hôte SSH n'est pas valide : utilisez un alias de ~/.ssh/config ou utilisateur@hôte.",
            ),
        };
        match lang {
            Lang::En => en,
            Lang::Fr => fr,
        }
    }
}

/// One configured remote machine as the engine sees it (`Snapshot::remote`, config order).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteStatus {
    /// `RemoteMachine::id`.
    pub id: String,
    pub state: RemoteState,
    /// Last successful read (unix secs), kept across restarts (from the machine's cache file).
    pub last_ok_at: Option<i64>,
    /// Transcript files (sessions) with usage in the machine's cache.
    pub sessions: u32,
    /// Compressed Codex rollouts (`.jsonl.zst`) the server could not read in the last round
    /// (no `compression.zstd` and no `zstd` command there).
    pub skipped_zst: u32,
    /// Why the last read failed (`state == Failed`).
    pub error: Option<RemoteErrorKind>,
}

/// What a connection test found (`Command::TestRemoteMachine`). Nothing is saved.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteTestReport {
    /// Python version on the server (`"3.14.4"`).
    pub python: String,
    /// Claude Code transcripts found (any age).
    pub claude_files: u32,
    /// Codex rollouts found (any age, plain and compressed).
    pub codex_files: u32,
    /// Of those, compressed rollouts (`.jsonl.zst`).
    pub zst_files: u32,
    /// The server can read compressed rollouts.
    pub zst_supported: bool,
}

/// A connection test's progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteTestState {
    Testing,
    Done { report: RemoteTestReport },
    Failed { error: RemoteErrorKind },
}

/// The last connection test (`Snapshot::remote_test`): for which host, and how it went.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTest {
    pub ssh_host: String,
    pub state: RemoteTestState,
}

/// The host is left out.
impl std::fmt::Debug for RemoteTest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTest")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_both_messages_and_a_changed_key_is_never_bypassed() {
        for kind in RemoteErrorKind::ALL {
            let en = kind.message(Lang::En);
            let fr = kind.message(Lang::Fr);
            assert!(!en.is_empty() && !fr.is_empty() && en != fr, "{kind:?}");
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.id()));
        }
        assert!(RemoteErrorKind::HostKeyUnknown
            .message(Lang::En)
            .contains("ssh {host}"));
        assert!(RemoteErrorKind::HostKeyUnknown
            .message(Lang::Fr)
            .contains("ssh {host}"));
        for lang in [Lang::En, Lang::Fr] {
            let changed = RemoteErrorKind::HostKeyChanged.message(lang).to_lowercase();
            for bypass in ["stricthostkeychecking", "known_hosts", "ssh-keygen", "-r "] {
                assert!(!changed.contains(bypass), "{changed}");
            }
        }
    }

    #[test]
    fn status_serde_defaults() {
        let s: RemoteStatus = serde_json::from_str(r#"{"id":"m-1"}"#).unwrap();
        assert_eq!(s.state, RemoteState::Never);
        let r = RemoteStatus {
            state: RemoteState::Reading { more: true },
            ..s
        };
        let back: RemoteStatus = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
        let t = RemoteTest {
            ssh_host: "alice@host".into(),
            state: RemoteTestState::Testing,
        };
        assert!(!format!("{t:?}").contains("alice"));
    }
}
