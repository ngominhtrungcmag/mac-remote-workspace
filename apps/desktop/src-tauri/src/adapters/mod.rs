pub mod keychain;
pub mod rdp;
pub mod sftp;
pub mod ssh;

use crate::domain::{
    NotificationEvent, SessionStatusChangedEvent, SshOutputEvent, TransferProgressEvent,
    TransferStatusChangedEvent, TrustChallengeEvent,
};
use std::sync::Mutex;

pub trait EventSink: Send + Sync {
    fn emit_session_status(&self, event: SessionStatusChangedEvent);
    fn emit_trust_challenge(&self, event: TrustChallengeEvent);
    fn emit_ssh_output(&self, event: SshOutputEvent);
    fn emit_transfer_progress(&self, event: TransferProgressEvent);
    fn emit_transfer_status(&self, event: TransferStatusChangedEvent);
    fn emit_notification(&self, event: NotificationEvent);
}

#[derive(Default)]
pub struct MemoryEventSink {
    pub session_events: Mutex<Vec<SessionStatusChangedEvent>>,
    pub trust_challenges: Mutex<Vec<TrustChallengeEvent>>,
    pub ssh_outputs: Mutex<Vec<SshOutputEvent>>,
    pub transfer_progress: Mutex<Vec<TransferProgressEvent>>,
    pub transfer_status: Mutex<Vec<TransferStatusChangedEvent>>,
    pub notifications: Mutex<Vec<NotificationEvent>>,
}

impl MemoryEventSink {
    pub fn new() -> Self {
        Self::default()
    }
}

impl EventSink for MemoryEventSink {
    fn emit_session_status(&self, event: SessionStatusChangedEvent) {
        self.session_events.lock().unwrap().push(event);
    }

    fn emit_trust_challenge(&self, event: TrustChallengeEvent) {
        self.trust_challenges.lock().unwrap().push(event);
    }

    fn emit_ssh_output(&self, event: SshOutputEvent) {
        self.ssh_outputs.lock().unwrap().push(event);
    }

    fn emit_transfer_progress(&self, event: TransferProgressEvent) {
        self.transfer_progress.lock().unwrap().push(event);
    }

    fn emit_transfer_status(&self, event: TransferStatusChangedEvent) {
        self.transfer_status.lock().unwrap().push(event);
    }

    fn emit_notification(&self, event: NotificationEvent) {
        self.notifications.lock().unwrap().push(event);
    }
}
