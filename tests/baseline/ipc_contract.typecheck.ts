import type {
  IpcCommandName,
  IpcRequest,
  Protocol,
} from "../../specs/ipc.types";

const trustedOnce: IpcRequest<"ssh.trust_decision"> = {
  requestId: "request-1",
  decision: "trust_once",
};

const restoredTransfers: IpcRequest<"transfer.list"> = { profileId: "profile-1" };

const newHost: IpcRequest<"host.upsert"> = {
  workspaceId: "workspace-1",
  displayName: "Dev",
  address: "dev.example.test",
  environment: "development",
};

const updatedHost: IpcRequest<"host.upsert"> = {
  id: "host-1",
  expectedVersion: 3,
  workspaceId: "workspace-1",
  displayName: "Dev",
  address: "dev.example.test",
  environment: "development",
};

// @ts-expect-error Updating an existing row requires its expected version.
const unversionedHostUpdate: IpcRequest<"host.upsert"> = {
  id: "host-1",
  workspaceId: "workspace-1",
  displayName: "Dev",
  address: "dev.example.test",
  environment: "development",
};

const spoofedTrust = {
  requestId: "request-1",
  decision: "trust_once",
  // @ts-expect-error The UI cannot submit or replace the server fingerprint.
  fingerprintSha256: "SHA256:untrusted",
} satisfies IpcRequest<"ssh.trust_decision">;

// @ts-expect-error Overwrite requires a core-issued target-bound confirmation.
const unconfirmedOverwrite: IpcRequest<"sftp.enqueue_transfer"> = {
  profileId: "profile-1",
  direction: "upload",
  localGrantId: "grant-1",
  remotePath: "/srv/app",
  conflictPolicy: "overwrite",
};

// RDP profiles are supported with authentication delegated to the external client.
const rdpProtocol: Protocol = "rdp";

// @ts-expect-error Metadata import/export stays outside the P0 command map.
const p1ImportCommand: IpcCommandName = "data.import_commit";

void [
  trustedOnce,
  restoredTransfers,
  newHost,
  updatedHost,
  unversionedHostUpdate,
  spoofedTrust,
  unconfirmedOverwrite,
  rdpProtocol,
  p1ImportCommand,
];

// @ts-expect-error RDP must never accept a password or Keychain reference.
const rdpWithSecret: ConnectionProfileInput = { hostId: "h", protocol: "rdp", port: 3389, username: "Administrator", authMethod: "password", credentialRefId: "secret-ref" };
void rdpWithSecret;
