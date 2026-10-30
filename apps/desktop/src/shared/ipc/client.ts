import type {
  AppError,
  AppErrorCode,
  AuthMethod,
  ConfirmationAction,
  ConfirmationChallenge,
  ConfirmationPreparationRequest,
  ConnectionProfileInput,
  ConnectionProfileSummary,
  CredentialKind,
  CredentialReference,
  Environment,
  Host,
  HostGroup,
  HostGroupInput,
  HostInput,
  Id,
  IpcCommandMap,
  IpcCommandName,
  IpcEventMap,
  IpcRequest,
  IpcResponse,
  LayoutSnapshot,
  LayoutSnapshotData,
  LayoutSnapshotInput,
  LayoutTab,
  LocalFileGrant,
  NotificationEvent,
  Protocol,
  RemoteFile,
  SessionStatus,
  SessionStatusChangedEvent,
  SessionSummary,
  SftpMutationRequest,
  SftpTransferRequest,
  SshOutputEvent,
  Success,
  Tag,
  TagInput,
  TransferProgressEvent,
  TransferStatus,
  TransferStatusChangedEvent,
  TransferSummary,
  TunnelStartRequest,
  TunnelStatus,
  TunnelStopRequest,
  TunnelSummary,
  TrustChallengeEvent,
  TrustDecisionRequest,
  Workspace,
  WorkspaceInput,
} from "../../../../../specs/ipc.types.ts";

export type {
  AppError,
  AppErrorCode,
  AuthMethod,
  ConfirmationAction,
  ConfirmationChallenge,
  ConfirmationPreparationRequest,
  ConnectionProfileInput,
  ConnectionProfileSummary,
  CredentialKind,
  CredentialReference,
  Environment,
  Host,
  HostGroup,
  HostGroupInput,
  HostInput,
  Id,
  IpcCommandMap,
  IpcCommandName,
  IpcEventMap,
  IpcRequest,
  IpcResponse,
  LayoutSnapshot,
  LayoutSnapshotData,
  LayoutSnapshotInput,
  LayoutTab,
  LocalFileGrant,
  NotificationEvent,
  Protocol,
  RemoteFile,
  SessionStatus,
  SessionStatusChangedEvent,
  SessionSummary,
  SftpMutationRequest,
  SftpTransferRequest,
  SshOutputEvent,
  Success,
  Tag,
  TagInput,
  TransferProgressEvent,
  TransferStatus,
  TransferStatusChangedEvent,
  TransferSummary,
  TunnelStartRequest,
  TunnelStatus,
  TunnelStopRequest,
  TunnelSummary,
  TrustChallengeEvent,
  TrustDecisionRequest,
  Workspace,
  WorkspaceInput,
};

export const IPC_COMMAND_TO_TAURI_HANDLER: Record<IpcCommandName, string> = {
  "workspace.list": "workspace_list",
  "workspace.upsert": "workspace_upsert",
  "workspace.delete": "workspace_delete",
  "group.list": "group_list",
  "group.upsert": "group_upsert",
  "group.delete": "group_delete",
  "host.list": "host_list",
  "host.upsert": "host_upsert",
  "host.delete": "host_delete",
  "profile.upsert": "profile_upsert",
  "profile.delete": "profile_delete",
  "tag.upsert": "tag_upsert",
  "tag.delete": "tag_delete",
  "host.tags.set": "host_tags_set",
  "credentials.list": "credentials_list",
  "credentials.store": "credentials_store",
  "credentials.remove": "credentials_remove",
  "credentials.unlink": "credentials_unlink",
  "confirmation.prepare": "confirmation_prepare",
  "local_files.pick": "local_files_pick",
  "layout.list": "layout_list",
  "layout.save": "layout_save",
  "session.list": "session_list",
  "ssh.connect": "ssh_connect",
  "rdp.client_status": "rdp_client_status",
  "rdp.launch_external": "rdp_launch_external",
  "ssh.trust_decision": "ssh_trust_decision",
  "ssh.write": "ssh_write",
  "ssh.resize": "ssh_resize",
  "ssh.disconnect": "ssh_disconnect",
  "ssh.tunnel_start": "ssh_tunnel_start",
  "ssh.tunnel_stop": "ssh_tunnel_stop",
  "sftp.list": "sftp_list",
  "sftp.enqueue_transfer": "sftp_enqueue_transfer",
  "sftp.cancel_transfer": "sftp_cancel_transfer",
  "transfer.list": "transfer_list",
  "sftp.mutate": "sftp_mutate",
};

interface TauriInternals {
  invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  transformCallback: (
    callback: (event: { event: string; id: number; payload: unknown }) => void,
    once?: boolean,
  ) => number;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
  }
}

export interface IpcTransport {
  invoke<C extends IpcCommandName>(
    command: C,
    request: IpcRequest<C>,
  ): Promise<IpcResponse<C>>;
  listen<E extends keyof IpcEventMap>(
    event: E,
    handler: (payload: IpcEventMap[E]) => void,
  ): Promise<() => void>;
}

type EventListenerSet = Set<(payload: unknown) => void>;
const localEventListeners = new Map<keyof IpcEventMap, EventListenerSet>();

export function emitLocalIpcEvent<E extends keyof IpcEventMap>(
  event: E,
  payload: IpcEventMap[E],
): void {
  const listeners = localEventListeners.get(event);
  if (!listeners) {
    return;
  }
  for (const listener of listeners) {
    listener(payload);
  }
}

function getTauriInternals(): TauriInternals | undefined {
  if (typeof window === "undefined") {
    return undefined;
  }
  return window.__TAURI_INTERNALS__;
}

const tauriNativeTransport: IpcTransport = {
  async invoke<C extends IpcCommandName>(
    command: C,
    request: IpcRequest<C>,
  ): Promise<IpcResponse<C>> {
    const internals = getTauriInternals();
    if (!internals) {
      throw {
        code: "UNEXPECTED_INTERNAL",
        message: `Tauri IPC runtime is unavailable for command ${command}.`,
        retryable: false,
      } satisfies AppError;
    }
    const handlerName = IPC_COMMAND_TO_TAURI_HANDLER[command];
    const payload =
      request === undefined
        ? {}
        : ({ request } as Record<string, unknown>);
    return (await internals.invoke(handlerName, payload)) as IpcResponse<C>;
  },

  async listen<E extends keyof IpcEventMap>(
    event: E,
    handler: (payload: IpcEventMap[E]) => void,
  ): Promise<() => void> {
    let set = localEventListeners.get(event);
    if (!set) {
      set = new Set();
      localEventListeners.set(event, set);
    }
    const wrappedLocal = (payload: unknown) => {
      handler(payload as IpcEventMap[E]);
    };
    set.add(wrappedLocal);

    const internals = getTauriInternals();
    if (!internals) {
      return () => {
        set?.delete(wrappedLocal);
      };
    }

    const callbackId = internals.transformCallback((tauriEvent) => {
      handler(tauriEvent.payload as IpcEventMap[E]);
    });
    const nativeEvent = event.replace(/\./g, ":");
    const eventId = (await internals.invoke("plugin:event|listen", {
      event: nativeEvent,
      target: { kind: "Any" },
      handler: callbackId,
    })) as number;

    return () => {
      set?.delete(wrappedLocal);
      void internals.invoke("plugin:event|unlisten", {
        event: nativeEvent,
        eventId,
      });
    };
  },
};

let activeTransport: IpcTransport | null = null;

export function setIpcTransport(transport: IpcTransport | null): void {
  activeTransport = transport;
}

export function hasNativeTauriIpc(): boolean {
  return Boolean(getTauriInternals()) || Boolean(activeTransport);
}

export async function invokeIpc<C extends IpcCommandName>(
  command: C,
  ...args: IpcRequest<C> extends undefined ? [] : [request: IpcRequest<C>]
): Promise<IpcResponse<C>> {
  const transport = activeTransport ?? tauriNativeTransport;
  const request = args[0] as IpcRequest<C>;
  return transport.invoke(command, request);
}

export async function listenIpcEvent<E extends keyof IpcEventMap>(
  event: E,
  handler: (payload: IpcEventMap[E]) => void,
): Promise<() => void> {
  const transport = activeTransport ?? tauriNativeTransport;
  return transport.listen(event, handler);
}

export function normalizeAppError(err: unknown): AppError {
  if (
    typeof err === "object" &&
    err !== null &&
    "code" in err &&
    "message" in err &&
    typeof (err as { code: unknown }).code === "string" &&
    typeof (err as { message: unknown }).message === "string"
  ) {
    const candidate = err as AppError;
    return {
      code: candidate.code,
      message: candidate.message,
      retryable: Boolean(candidate.retryable),
      operationId: candidate.operationId,
      details: candidate.details,
    };
  }
  if (err instanceof Error) {
    return {
      code: "UNEXPECTED_INTERNAL",
      message: err.message,
      retryable: false,
    };
  }
  return {
    code: "UNEXPECTED_INTERNAL",
    message: String(err),
    retryable: false,
  };
}

export function encodeTerminalInput(text: string): number[] {
  const encoder = new TextEncoder();
  return Array.from(encoder.encode(text));
}

export function decodeTerminalOutput(base64Chunk: string): string {
  if (typeof globalThis.atob === "function") {
    const binary = globalThis.atob(base64Chunk);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    const decoder = new TextDecoder("utf-8", { fatal: false });
    return decoder.decode(bytes);
  }
  return "";
}
