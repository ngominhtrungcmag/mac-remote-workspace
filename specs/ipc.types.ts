/** P0 + external RDP (P1) logical IPC contract from D08; dotted names are facade names. */

export type Id = string;
export type Protocol = 'ssh' | 'rdp';
export type Environment = 'development' | 'staging' | 'production';
export type CredentialKind = 'password' | 'key_passphrase';
export type AuthMethod = 'password' | 'private_key' | 'ssh_agent' | 'external';
export type VersionedUpsert =
  | { id?: undefined; expectedVersion?: never }
  | { id: Id; expectedVersion: number };

export type SessionStatus =
  | 'resolving'
  | 'connecting'
  | 'verifying_host'
  | 'authenticating'
  | 'connected'
  | 'interrupted'
  | 'closing'
  | 'closed'
  | 'failed';

export type TransferStatus =
  | 'created'
  | 'validating'
  | 'running'
  | 'verifying'
  | 'completed'
  | 'failed'
  | 'cancelled'
  | 'interrupted';

export type AppErrorCode =
  | 'INVALID_INPUT'
  | 'NOT_FOUND'
  | 'CONFLICT'
  | 'PERMISSION_DENIED'
  | 'DNS_RESOLUTION_FAILED'
  | 'TCP_TIMEOUT'
  | 'TCP_REFUSED'
  | 'HOST_KEY_UNKNOWN'
  | 'HOST_KEY_MISMATCH'
  | 'SSH_NEGOTIATION_FAILED'
  | 'AUTH_FAILED'
  | 'CREDENTIAL_UNAVAILABLE'
  | 'CREDENTIAL_ACCESS_DENIED'
  | 'RDP_CLIENT_MISSING'
  | 'RDP_LAUNCH_FAILED'
  | 'SESSION_NOT_FOUND'
  | 'SFTP_PERMISSION_DENIED'
  | 'TRANSFER_INTERRUPTED'
  | 'TRANSFER_CONFLICT'
  | 'LOCAL_PERMISSION_DENIED'
  | 'CANCELLED'
  | 'UNEXPECTED_INTERNAL';

export interface AppError {
  code: AppErrorCode;
  message: string;
  retryable: boolean;
  operationId?: Id;
  details?: Record<string, string | number | boolean>;
}

export interface Success {
  ok: true;
}

export interface Workspace {
  id: Id;
  name: string;
  color: string | null;
  createdAt: string;
  updatedAt: string;
  version: number;
}

export type WorkspaceInput = {
  name: string;
  color?: string | null;
} & VersionedUpsert;

export interface HostGroup {
  id: Id;
  workspaceId: Id;
  name: string;
  sortOrder: number;
  updatedAt: string;
  version: number;
}

export type HostGroupInput = {
  workspaceId: Id;
  name: string;
  sortOrder?: number;
} & VersionedUpsert;

export interface Tag {
  id: Id;
  name: string;
  updatedAt: string;
  version: number;
}

export type TagInput = { name: string } & VersionedUpsert;

export interface Host {
  id: Id;
  workspaceId: Id;
  groupId: Id | null;
  displayName: string;
  address: string;
  environment: Environment;
  tags: Tag[];
  profiles: ConnectionProfileSummary[];
  createdAt: string;
  updatedAt: string;
  version: number;
}

export type HostInput = {
  workspaceId: Id;
  groupId?: Id | null;
  displayName: string;
  address: string;
  environment: Environment;
} & VersionedUpsert;

export interface ConnectionProfileSummary {
  id: Id;
  protocol: Protocol;
  port: number;
  username: string;
  authMethod: AuthMethod;
  hasCredentialRef: boolean;
  privateKeyFileName?: string;
  version: number;
}

type ConnectionProfileFields =
  | { hostId: Id; protocol: 'rdp'; port: number; username: string; authMethod: 'external' }
  | {
      hostId: Id;
      protocol: 'ssh';
      port: number;
      username: string;
      authMethod: 'password';
      credentialRefId?: Id;
    }
  | {
      hostId: Id;
      protocol: 'ssh';
      port: number;
      username: string;
      authMethod: 'private_key';
      privateKeyGrantId: Id;
      credentialRefId?: Id;
    }
  | {
      hostId: Id;
      protocol: 'ssh';
      port: number;
      username: string;
      authMethod: 'ssh_agent';
    };
export type ConnectionProfileInput = ConnectionProfileFields & VersionedUpsert;

export interface CredentialReference {
  id: Id;
  label: string;
  kind: CredentialKind;
}

export interface LocalFileGrant {
  id: Id;
  purpose: 'upload_file' | 'download_directory' | 'ssh_private_key';
  displayName: string;
}

export interface SessionSummary {
  id: Id;
  connectionProfileId: Id;
  startedAt: string;
  endedAt: string | null;
  status: SessionStatus;
  errorCode?: AppErrorCode;
}

export type TunnelStatus = 'listening';

export interface TunnelStartRequest {
  sessionId: Id;
  localPort: number;
  remoteHost: string;
  remotePort: number;
}

export interface TunnelStopRequest {
  sessionId: Id;
  tunnelId: Id;
}

export interface TunnelSummary extends TunnelStartRequest {
  id: Id;
  localAddress: '127.0.0.1';
  status: TunnelStatus;
}

export interface TransferSummary {
  id: Id;
  connectionProfileId: Id;
  direction: 'upload' | 'download';
  remotePath: string;
  bytesTotal: number | null;
  bytesTransferred: number;
  status: TransferStatus;
  errorCode?: AppErrorCode;
}

export interface ConfirmationChallenge {
  confirmationToken: Id;
  action: ConfirmationAction;
  summary: string;
  expiresAt: string;
}

export type ConfirmationAction =
  | 'workspace.delete'
  | 'group.delete'
  | 'host.delete'
  | 'profile.delete'
  | 'tag.delete'
  | 'credentials.unlink'
  | 'credentials.remove'
  | 'sftp.rename'
  | 'sftp.delete'
  | 'sftp.overwrite';

export type ConfirmationPreparationRequest =
  | { action: 'workspace.delete'; workspaceId: Id }
  | { action: 'group.delete'; groupId: Id }
  | { action: 'host.delete'; hostId: Id }
  | { action: 'profile.delete'; profileId: Id }
  | { action: 'tag.delete'; tagId: Id }
  | { action: 'credentials.unlink'; credentialRefId: Id; connectionProfileIds: Id[] }
  | { action: 'credentials.remove'; credentialRefId: Id }
  | { action: 'sftp.rename'; sessionId: Id; path: string; targetPath: string }
  | { action: 'sftp.delete'; sessionId: Id; path: string }
  | {
      action: 'sftp.overwrite';
      transfer: {
        profileId: Id;
        direction: 'upload' | 'download';
        localGrantId: Id;
        remotePath: string;
        conflictPolicy: 'overwrite';
      };
    };

export interface LayoutTab {
  id: Id;
  kind: 'terminal' | 'sftp';
  profileId: Id;
}

export interface LayoutSnapshotData {
  version: 1;
  tabs: LayoutTab[];
  activeTabId: Id | null;
}

export interface LayoutSnapshot {
  id: Id;
  workspaceId: Id | null;
  name: string;
  snapshot: LayoutSnapshotData;
  updatedAt: string;
  version: number;
}

export type LayoutSnapshotInput = {
  workspaceId?: Id | null;
  name: string;
  snapshot: LayoutSnapshotData;
} & VersionedUpsert;

export interface TrustChallengeEvent {
  requestId: Id;
  sessionId: Id;
  profileId: Id;
  endpoint: string;
  port: number;
  keyAlgorithm: string;
  fingerprintSha256: string;
  expiresAt: string;
}

export interface TrustDecisionRequest {
  requestId: Id;
  decision: 'reject' | 'trust_once' | 'trust_and_save';
}

export interface RemoteFile {
  name: string;
  path: string;
  kind: 'file' | 'directory' | 'symlink' | 'other';
  size: number | null;
  modifiedAt: string | null;
  permissions: string | null;
}

export interface SessionStatusChangedEvent {
  sessionId: Id;
  status: SessionStatus;
  error?: AppError;
}

export interface SshOutputEvent {
  sessionId: Id;
  sequence: number;
  base64Chunk: string;
}

export interface TransferProgressEvent {
  jobId: Id;
  transferredBytes: number;
  totalBytes?: number;
}

export interface TransferStatusChangedEvent {
  jobId: Id;
  status: TransferStatus;
  error?: AppError;
}

export interface NotificationEvent {
  severity: 'info' | 'warning' | 'error';
  code: AppErrorCode;
  operationId?: Id;
}

export interface SftpMutationRequest {
  sessionId: Id;
  mutation:
    | { action: 'mkdir'; path: string }
    | { action: 'rename'; path: string; targetPath: string; confirmationToken: Id }
    | { action: 'delete'; path: string; confirmationToken: Id };
}

export type SftpTransferRequest =
  | {
      profileId: Id;
      direction: 'upload';
      localGrantId: Id;
      remotePath: string;
      conflictPolicy: 'skip' | 'rename';
    }
  | {
      profileId: Id;
      direction: 'upload';
      localGrantId: Id;
      remotePath: string;
      conflictPolicy: 'overwrite';
      confirmationToken: Id;
    }
  | {
      profileId: Id;
      direction: 'download';
      localGrantId: Id;
      remotePath: string;
      conflictPolicy: 'skip' | 'rename';
    }
  | {
      profileId: Id;
      direction: 'download';
      localGrantId: Id;
      remotePath: string;
      conflictPolicy: 'overwrite';
      confirmationToken: Id;
    };

export interface IpcCommandMap {
  'workspace.list': { request: undefined; response: Workspace[] };
  'workspace.upsert': { request: WorkspaceInput; response: Workspace };
  'workspace.delete': { request: { workspaceId: Id; confirmationToken: Id }; response: Success };
  'group.list': { request: { workspaceId: Id }; response: HostGroup[] };
  'group.upsert': { request: HostGroupInput; response: HostGroup };
  'group.delete': { request: { groupId: Id; confirmationToken: Id }; response: Success };
  'host.list': {
    request: { workspaceId?: Id; query?: string };
    response: Host[];
  };
  'host.upsert': { request: HostInput; response: Host };
  'host.delete': { request: { hostId: Id; confirmationToken: Id }; response: Success };
  'profile.upsert': { request: ConnectionProfileInput; response: ConnectionProfileSummary };
  'profile.delete': { request: { profileId: Id; confirmationToken: Id }; response: Success };
  'tag.upsert': { request: TagInput; response: Tag };
  'tag.delete': { request: { tagId: Id; confirmationToken: Id }; response: Success };
  'host.tags.set': { request: { hostId: Id; tagIds: Id[] }; response: Success };
  'credentials.list': { request: undefined; response: CredentialReference[] };
  'credentials.store': {
    request: { kind: CredentialKind; label: string; value: string };
    response: CredentialReference;
  };
  'credentials.remove': {
    request: { credentialRefId: Id; confirmationToken: Id };
    response: Success;
  };
  'credentials.unlink': {
    request: {
      credentialRefId: Id;
      connectionProfileIds: Id[];
      confirmationToken: Id;
    };
    response: { unlinkedProfileIds: Id[] };
  };
  'confirmation.prepare': {
    request: ConfirmationPreparationRequest;
    response: ConfirmationChallenge;
  };
  'local_files.pick': {
    request: { purpose: LocalFileGrant['purpose']; multiple?: boolean };
    response: LocalFileGrant[];
  };
  'layout.list': { request: { workspaceId?: Id }; response: LayoutSnapshot[] };
  'layout.save': { request: LayoutSnapshotInput; response: LayoutSnapshot };
  'session.list': { request: { workspaceId?: Id }; response: SessionSummary[] };
  'rdp.client_status': { request: undefined; response: { available: boolean; clientName: string } };
  'rdp.launch_external': { request: { profileId: Id }; response: { operationId: Id; status: 'launched' } };
  'ssh.connect': {
    request: { profileId: Id };
    response: { sessionId: Id; operationId: Id; status: 'resolving' | 'connecting' };
  };
  'ssh.trust_decision': { request: TrustDecisionRequest; response: Success };
  'ssh.write': { request: { sessionId: Id; bytes: number[] }; response: { acceptedBytes: number } };
  'ssh.resize': { request: { sessionId: Id; columns: number; rows: number }; response: Success };
  'ssh.disconnect': { request: { sessionId: Id }; response: Success };
  'ssh.tunnel_start': { request: TunnelStartRequest; response: TunnelSummary };
  'ssh.tunnel_stop': { request: TunnelStopRequest; response: Success };
  'sftp.list': { request: { sessionId: Id; path: string }; response: RemoteFile[] };
  'sftp.enqueue_transfer': {
    request: SftpTransferRequest;
    response: { jobId: Id; operationId: Id; status: TransferStatus };
  };
  'sftp.cancel_transfer': { request: { jobId: Id }; response: Success };
  'transfer.list': {
    request: { profileId?: Id };
    response: TransferSummary[];
  };
  'sftp.mutate': { request: SftpMutationRequest; response: { operationId: Id } };
}

export type IpcCommandName = keyof IpcCommandMap;
export type IpcRequest<C extends IpcCommandName> = IpcCommandMap[C]['request'];
export type IpcResponse<C extends IpcCommandName> = IpcCommandMap[C]['response'];

export interface IpcEventMap {
  'session.statusChanged': SessionStatusChangedEvent;
  'ssh.hostTrustRequired': TrustChallengeEvent;
  'ssh.output': SshOutputEvent;
  'transfer.progress': TransferProgressEvent;
  'transfer.statusChanged': TransferStatusChangedEvent;
  notification: NotificationEvent;
}

/** P1-only metadata import/export types; these commands are not in IpcCommandMap. */
export interface MetadataExportP1 {
  command: 'data.export';
  request: { selection: { workspaceIds?: Id[]; hostIds?: Id[] }; targetToken: Id };
  response: { operationId: Id };
}

export interface MetadataImportPreviewP1 {
  command: 'data.import_preview';
  request: { sourceToken: Id };
  response: {
    previewId: Id;
    validCount: number;
    invalidCount: number;
    duplicates: Array<{ importedHostId: Id; existingHostId: Id }>;
  };
}

export interface MetadataImportCommitP1 {
  command: 'data.import_commit';
  request: {
    previewId: Id;
    decisions: Array<{ importedHostId: Id; decision: 'skip' | 'merge' | 'create_copy' }>;
  };
  response: { importedCount: number; skippedCount: number };
}
