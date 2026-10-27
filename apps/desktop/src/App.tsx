import {
  type KeyboardEvent as ReactKeyboardEvent,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import "./App.css";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { Badge } from "./components/ui/badge";
import {
  Table,
  TableHeader,
  TableBody,
  TableRow,
  TableHead,
  TableCell,
} from "./components/ui/table";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "./components/ui/dialog";
import { ScrollbarAutohide } from "./components/ScrollbarAutohide";
import { SelectField } from "./components/SelectField";
import {
  Layers,
  Server,
  Terminal,
  Folder,
  FolderTree,
  Settings,
  KeyRound,
  Plus,
  Monitor,
  Copy,
  ExternalLink,
} from "lucide-react";
import {
  type AppError,
  type AuthMethod,
  type ConnectionProfileSummary,
  type ConfirmationChallenge,
  type ConfirmationPreparationRequest,
  type CredentialKind,
  type CredentialReference,
  type Environment,
  type Host,
  type HostGroup,
  type Protocol,
  type Id,
  type LayoutSnapshotData,
  type LayoutTab,
  type LocalFileGrant,
  type RemoteFile,
  type SessionStatus,
  type SessionSummary,
  type TransferSummary,
  type TrustChallengeEvent,
  type Workspace,
  decodeTerminalOutput,
  encodeTerminalInput,
  hasNativeTauriIpc,
  invokeIpc,
  listenIpcEvent,
  normalizeAppError,
} from "./shared/ipc/client";

export interface WorkspaceTabRuntime extends LayoutTab {
  sessionId: Id | null;
  status: SessionStatus | "restored_disconnected";
  remotePath: string;
  columns: number;
  rows: number;
  error?: AppError;
}

export interface AppInitialState {
  workspaces?: Workspace[];
  activeWorkspaceId?: Id | null;
  groups?: HostGroup[];
  selectedGroupId?: Id | "all";
  hosts?: Host[];
  searchQuery?: string;
  credentials?: CredentialReference[];
  tabs?: WorkspaceTabRuntime[];
  activeTabId?: Id | null;
  terminalBuffers?: Record<Id, string>;
  sftpEntriesBySession?: Record<Id, RemoteFile[]>;
  transfers?: TransferSummary[];
  sessions?: SessionSummary[];
  trustChallenge?: TrustChallengeEvent | null;
  pendingConfirmation?: {
    challenge: ConfirmationChallenge;
    description: string;
  } | null;
  activeBannerError?: AppError | null;
}

export function isImeComposingKeyEvent(event: {
  nativeEvent?: { isComposing?: boolean };
  isComposing?: boolean;
  keyCode?: number;
}): boolean {
  return Boolean(
    event.isComposing ||
    event.nativeEvent?.isComposing ||
    event.keyCode === 229,
  );
}

export function filterHostsInventory(
  hosts: Host[],
  selectedGroupId: Id | "all",
  searchQuery: string,
): Host[] {
  const normalizedQuery = searchQuery.trim().toLowerCase();
  return hosts.filter((host) => {
    if (selectedGroupId !== "all" && host.groupId !== selectedGroupId) {
      return false;
    }
    if (!normalizedQuery) {
      return true;
    }
    const matchesHost =
      host.displayName.toLowerCase().includes(normalizedQuery) ||
      host.address.toLowerCase().includes(normalizedQuery);
    const matchesTag = host.tags.some((tag) =>
      tag.name.toLowerCase().includes(normalizedQuery),
    );
    const matchesProfile = host.profiles.some((profile) =>
      profile.username.toLowerCase().includes(normalizedQuery),
    );
    return matchesHost || matchesTag || matchesProfile;
  });
}

export function restoreTabsAsDisconnectedPlaceholders(
  snapshot: LayoutSnapshotData,
): WorkspaceTabRuntime[] {
  return snapshot.tabs.map((tab) => ({
    id: tab.id,
    kind: tab.kind,
    profileId: tab.profileId,
    sessionId: null,
    status: "restored_disconnected",
    remotePath: ".",
    columns: 100,
    rows: 30,
  }));
}

export default function App({
  initialState,
}: {
  initialState?: AppInitialState;
}) {
  const [workspaces, setWorkspaces] = useState<Workspace[]>(
    initialState?.workspaces ?? [],
  );
  const [activeWorkspaceId, setActiveWorkspaceId] = useState<Id | null>(
    initialState?.activeWorkspaceId ??
      initialState?.workspaces?.[0]?.id ??
      null,
  );
  const [groups, setGroups] = useState<HostGroup[]>(initialState?.groups ?? []);
  const [selectedGroupId, setSelectedGroupId] = useState<Id | "all">(
    initialState?.selectedGroupId ?? "all",
  );
  const [hosts, setHosts] = useState<Host[]>(initialState?.hosts ?? []);
  const [searchQuery, setSearchQuery] = useState<string>(
    initialState?.searchQuery ?? "",
  );
  const [credentials, setCredentials] = useState<CredentialReference[]>(
    initialState?.credentials ?? [],
  );
  const [tabs, setTabs] = useState<WorkspaceTabRuntime[]>(
    initialState?.tabs ?? [],
  );
  const [activeTabId, setActiveTabId] = useState<Id | null>(
    initialState?.activeTabId ?? initialState?.tabs?.[0]?.id ?? null,
  );
  const [terminalBuffers, setTerminalBuffers] = useState<Record<Id, string>>(
    initialState?.terminalBuffers ?? {},
  );
  const [sftpEntriesBySession, setSftpEntriesBySession] = useState<
    Record<Id, RemoteFile[]>
  >(initialState?.sftpEntriesBySession ?? {});
  const [transfers, setTransfers] = useState<TransferSummary[]>(
    initialState?.transfers ?? [],
  );
  const [sessions, setSessions] = useState<SessionSummary[]>(
    initialState?.sessions ?? [],
  );
  const [trustChallenge, setTrustChallenge] =
    useState<TrustChallengeEvent | null>(initialState?.trustChallenge ?? null);
  const [pendingConfirmation, setPendingConfirmation] = useState<{
    challenge: ConfirmationChallenge;
    description: string;
    onConfirm?: (token: Id) => Promise<void>;
  } | null>(initialState?.pendingConfirmation ?? null);
  const [activeBannerError, setActiveBannerError] = useState<AppError | null>(
    initialState?.activeBannerError ?? null,
  );

  // Forms state
  const [newWorkspaceName, setNewWorkspaceName] = useState("");
  const [newGroupName, setNewGroupName] = useState("");
  const [hostForm, setHostForm] = useState<{
    id?: Id;
    expectedVersion?: number;
    displayName: string;
    address: string;
    environment: Environment;
    groupId: Id | "";
    tagName: string;
  }>({
    displayName: "",
    address: "",
    environment: "development",
    groupId: "",
    tagName: "",
  });

  const [profileForm, setProfileForm] = useState<{
    hostId: Id;
    protocol: Protocol;
    port: number;
    username: string;
    authMethod: AuthMethod;
    credentialRefId: Id;
    privateKeyGrant: LocalFileGrant | null;
  }>({
    hostId: initialState?.hosts?.[0]?.id ?? "",
    protocol: "ssh",
    port: 22,
    username: "root",
    authMethod: "password",
    credentialRefId: "",
    privateKeyGrant: null,
  });

  const [vaultForm, setVaultForm] = useState<{
    kind: CredentialKind;
    label: string;
    value: string;
  }>({
    kind: "password",
    label: "",
    value: "",
  });

  const [terminalCommandInput, setTerminalCommandInput] = useState("");
  const [sftpConflictPolicy, setSftpConflictPolicy] = useState<
    "rename" | "skip" | "overwrite"
  >("rename");
  const [newFolderName, setNewFolderName] = useState("");

  const [panel, setPanel] = useState<"host" | "vault" | "settings" | null>(
    null,
  );
  const [selectedHostId, setSelectedHostId] = useState<Id | null>(
    initialState?.hosts?.[0]?.id ?? null,
  );
  const [selectedProfileId, setSelectedProfileId] = useState<Id | null>(null);
  const [inventoryLoading, setInventoryLoading] = useState(
    hasNativeTauriIpc() && !initialState,
  );
  const [rdpClient, setRdpClient] = useState<boolean | null>(null);
  const [rdpLaunch, setRdpLaunch] = useState<
    Record<Id, "launching" | "launched" | "failed">
  >({});
  const [copiedEndpoint, setCopiedEndpoint] = useState<string | null>(null);

  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const ipcReady = hasNativeTauriIpc();

  useEffect(() => {
    if (panel !== "settings" || !ipcReady) return;
    let cancelled = false;
    void invokeIpc("rdp.client_status")
      .then((result) => {
        if (!cancelled) setRdpClient(result.available);
      })
      .catch((err) => {
        if (!cancelled) setActiveBannerError(normalizeAppError(err));
      });
    return () => {
      cancelled = true;
    };
  }, [panel, ipcReady]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        searchInputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, []);

  // Initial hydration and IPC event listeners when running with Tauri or mock transport
  useEffect(() => {
    if (!hasNativeTauriIpc()) {
      return;
    }
    let mounted = true;
    const unlisteners: Array<() => void> = [];

    async function hydrate() {
      try {
        const [wsList, credList, sessionList, transferList] = await Promise.all(
          [
            invokeIpc("workspace.list"),
            invokeIpc("credentials.list"),
            invokeIpc("session.list", {}),
            invokeIpc("transfer.list", {}),
          ],
        );
        if (!mounted) {
          return;
        }
        let targetWorkspaceId = wsList[0]?.id ?? null;
        let resolvedWorkspaces = wsList;
        if (wsList.length === 0) {
          const defaultWs = await invokeIpc("workspace.upsert", {
            name: "Default Workspace",
            color: "#0f5cc0",
          });
          resolvedWorkspaces = [defaultWs];
          targetWorkspaceId = defaultWs.id;
        }
        setWorkspaces(resolvedWorkspaces);
        setActiveWorkspaceId(targetWorkspaceId);
        setCredentials(credList);
        setSessions(sessionList);
        setTransfers(transferList);

        if (targetWorkspaceId) {
          const [grpList, hostList, layouts] = await Promise.all([
            invokeIpc("group.list", { workspaceId: targetWorkspaceId }),
            invokeIpc("host.list", { workspaceId: targetWorkspaceId }),
            invokeIpc("layout.list", { workspaceId: targetWorkspaceId }),
          ]);
          if (!mounted) {
            return;
          }
          setGroups(grpList);
          setHosts(hostList);
          if (hostList[0] && !profileForm.hostId) {
            setProfileForm((prev) => ({ ...prev, hostId: hostList[0].id }));
          }
          if (layouts[0]) {
            const restored = restoreTabsAsDisconnectedPlaceholders(
              layouts[0].snapshot,
            );
            setTabs(restored);
            setActiveTabId(
              layouts[0].snapshot.activeTabId ?? restored[0]?.id ?? null,
            );
          }
        }
      } catch (err) {
        if (mounted) {
          setActiveBannerError(normalizeAppError(err));
        }
      } finally {
        if (mounted) setInventoryLoading(false);
      }
    }

    async function subscribeEvents() {
      unlisteners.push(
        await listenIpcEvent("session.statusChanged", (evt) => {
          setTabs((prev) =>
            prev.map((tab) =>
              tab.sessionId === evt.sessionId
                ? { ...tab, status: evt.status, error: evt.error }
                : tab,
            ),
          );
          if (evt.error) {
            setActiveBannerError(evt.error);
          }
        }),
      );
      unlisteners.push(
        await listenIpcEvent("ssh.hostTrustRequired", (challenge) => {
          setPanel(null);
          setVaultForm((prev) => ({ ...prev, value: "" }));
          setTrustChallenge(challenge);
        }),
      );
      unlisteners.push(
        await listenIpcEvent("ssh.output", (evt) => {
          const chunk = decodeTerminalOutput(evt.base64Chunk);
          setTerminalBuffers((prev) => {
            const current = prev[evt.sessionId] ?? "";
            const next = (current + chunk).slice(-65536);
            return { ...prev, [evt.sessionId]: next };
          });
        }),
      );
      unlisteners.push(
        await listenIpcEvent("transfer.progress", (evt) => {
          setTransfers((prev) =>
            prev.map((item) =>
              item.id === evt.jobId
                ? {
                    ...item,
                    bytesTransferred: evt.transferredBytes,
                    bytesTotal: evt.totalBytes ?? item.bytesTotal,
                  }
                : item,
            ),
          );
        }),
      );
      unlisteners.push(
        await listenIpcEvent("transfer.statusChanged", (evt) => {
          setTransfers((prev) =>
            prev.map((item) =>
              item.id === evt.jobId
                ? { ...item, status: evt.status, errorCode: evt.error?.code }
                : item,
            ),
          );
          if (evt.error) {
            setActiveBannerError(evt.error);
          }
        }),
      );
      unlisteners.push(
        await listenIpcEvent("notification", (evt) => {
          if (evt.severity === "error") {
            setActiveBannerError({
              code: evt.code,
              message: `System notification: ${evt.code}`,
              retryable: false,
              operationId: evt.operationId,
            });
          }
        }),
      );
    }

    void hydrate();
    void subscribeEvents();

    return () => {
      mounted = false;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);

  const filteredHosts = useMemo(
    () => filterHostsInventory(hosts, selectedGroupId, searchQuery),
    [hosts, selectedGroupId, searchQuery],
  );

  const selectedHost =
    filteredHosts.find((host) => host.id === selectedHostId) ??
    filteredHosts[0] ??
    null;
  const selectedProfile =
    selectedHost?.profiles.find(
      (profile) => profile.id === selectedProfileId,
    ) ??
    selectedHost?.profiles[0] ??
    null;

  const profileLookup = useMemo(() => {
    const map = new Map<
      Id,
      { host: Host; profile: Host["profiles"][number] }
    >();
    for (const host of hosts) {
      for (const profile of host.profiles) {
        map.set(profile.id, { host, profile });
      }
    }
    return map;
  }, [hosts]);

  const activeTab = useMemo(
    () => tabs.find((tab) => tab.id === activeTabId) ?? null,
    [tabs, activeTabId],
  );

  const activeTabContext = useMemo(() => {
    if (!activeTab) {
      return null;
    }
    return profileLookup.get(activeTab.profileId) ?? null;
  }, [activeTab, profileLookup]);

  const activeSessionCount = useMemo(
    () =>
      tabs.filter(
        (t) =>
          t.status === "connected" ||
          t.status === "connecting" ||
          t.status === "authenticating" ||
          t.status === "verifying_host",
      ).length || sessions.filter((s) => s.status === "connected").length,
    [tabs, sessions],
  );

  const activeTransferCount = useMemo(
    () =>
      transfers.filter(
        (t) =>
          t.status === "running" ||
          t.status === "validating" ||
          t.status === "verifying",
      ).length,
    [transfers],
  );

  async function refreshInventory(workspaceId: Id | null) {
    if (!workspaceId) {
      return;
    }
    setInventoryLoading(true);
    try {
      const [grpList, hostList, credList] = await Promise.all([
        invokeIpc("group.list", { workspaceId }),
        invokeIpc("host.list", { workspaceId }),
        invokeIpc("credentials.list"),
      ]);
      setGroups(grpList);
      setHosts(hostList);
      setCredentials(credList);
    } finally {
      setInventoryLoading(false);
    }
  }

  async function requestDestructiveConfirmation(
    request: ConfirmationPreparationRequest,
    description: string,
    onConfirm: (token: Id) => Promise<void>,
  ) {
    try {
      const challenge = await invokeIpc("confirmation.prepare", request);
      setPanel(null);
      setVaultForm((prev) => ({ ...prev, value: "" }));
      setPendingConfirmation({
        challenge,
        description,
        onConfirm,
      });
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleCreateWorkspace() {
    if (!newWorkspaceName.trim()) {
      return;
    }
    try {
      const created = await invokeIpc("workspace.upsert", {
        name: newWorkspaceName.trim(),
        color: "#0f5cc0",
      });
      setWorkspaces((prev) => [...prev, created]);
      setActiveWorkspaceId(created.id);
      setNewWorkspaceName("");
      await refreshInventory(created.id);
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleCreateGroup() {
    if (!activeWorkspaceId || !newGroupName.trim()) {
      return;
    }
    try {
      await invokeIpc("group.upsert", {
        workspaceId: activeWorkspaceId,
        name: newGroupName.trim(),
      });
      setNewGroupName("");
      await refreshInventory(activeWorkspaceId);
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleSaveHost() {
    if (
      !activeWorkspaceId ||
      !hostForm.displayName.trim() ||
      !hostForm.address.trim()
    ) {
      return;
    }
    try {
      const payload =
        hostForm.id && hostForm.expectedVersion !== undefined
          ? {
              id: hostForm.id,
              expectedVersion: hostForm.expectedVersion,
              workspaceId: activeWorkspaceId,
              groupId: hostForm.groupId || null,
              displayName: hostForm.displayName.trim(),
              address: hostForm.address.trim(),
              environment: hostForm.environment,
            }
          : {
              workspaceId: activeWorkspaceId,
              groupId: hostForm.groupId || null,
              displayName: hostForm.displayName.trim(),
              address: hostForm.address.trim(),
              environment: hostForm.environment,
            };

      const savedHost = await invokeIpc("host.upsert", payload);
      if (hostForm.tagName.trim()) {
        const savedTag = await invokeIpc("tag.upsert", {
          name: hostForm.tagName.trim(),
        });
        await invokeIpc("host.tags.set", {
          hostId: savedHost.id,
          tagIds: [savedTag.id],
        });
      }
      setSelectedHostId(savedHost.id);
      setHostForm((prev) => ({
        ...prev,
        id: savedHost.id,
        expectedVersion: savedHost.version,
        displayName: savedHost.displayName,
        address: savedHost.address,
        environment: savedHost.environment,
        groupId: savedHost.groupId ?? "",
      }));
      setProfileForm((prev) => ({ ...prev, hostId: savedHost.id }));
      await refreshInventory(activeWorkspaceId);
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handlePickPrivateKey() {
    try {
      const grants = await invokeIpc("local_files.pick", {
        purpose: "ssh_private_key",
        multiple: false,
      });
      if (grants[0]) {
        setProfileForm((prev) => ({ ...prev, privateKeyGrant: grants[0] }));
      }
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleSaveProfile() {
    if (!profileForm.hostId || !profileForm.username.trim()) {
      return;
    }
    try {
      let savedProfile: ConnectionProfileSummary;
      if (profileForm.protocol === "rdp") {
        savedProfile = await invokeIpc("profile.upsert", {
          hostId: profileForm.hostId,
          protocol: "rdp",
          port: profileForm.port,
          username: profileForm.username.trim(),
          authMethod: "external",
        });
      } else if (profileForm.authMethod === "password") {
        savedProfile = await invokeIpc("profile.upsert", {
          hostId: profileForm.hostId,
          protocol: "ssh",
          port: profileForm.port,
          username: profileForm.username.trim(),
          authMethod: "password",
          credentialRefId: profileForm.credentialRefId || undefined,
        });
      } else if (profileForm.authMethod === "private_key") {
        if (!profileForm.privateKeyGrant) {
          setActiveBannerError({
            code: "INVALID_INPUT",
            message: "Please pick a local SSH private key file before saving.",
            retryable: false,
          });
          return;
        }
        savedProfile = await invokeIpc("profile.upsert", {
          hostId: profileForm.hostId,
          protocol: "ssh",
          port: profileForm.port,
          username: profileForm.username.trim(),
          authMethod: "private_key",
          privateKeyGrantId: profileForm.privateKeyGrant.id,
          credentialRefId: profileForm.credentialRefId || undefined,
        });
      } else {
        savedProfile = await invokeIpc("profile.upsert", {
          hostId: profileForm.hostId,
          protocol: "ssh",
          port: profileForm.port,
          username: profileForm.username.trim(),
          authMethod: "ssh_agent",
        });
      }
      await refreshInventory(activeWorkspaceId);
      setSelectedHostId(profileForm.hostId);
      setSelectedProfileId(savedProfile.id);
      setPanel(null);
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleStoreCredential() {
    if (!vaultForm.label.trim() || !vaultForm.value) {
      return;
    }
    try {
      const ref = await invokeIpc("credentials.store", {
        kind: vaultForm.kind,
        label: vaultForm.label.trim(),
        value: vaultForm.value,
      });
      setVaultForm({ kind: "password", label: "", value: "" });
      setCredentials((prev) => [...prev, ref]);
      setProfileForm((prev) => ({ ...prev, credentialRefId: ref.id }));
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleLaunchRdp(profileId: Id) {
    setRdpLaunch((prev) => ({ ...prev, [profileId]: "launching" }));
    try {
      await invokeIpc("rdp.launch_external", { profileId });
      setRdpLaunch((prev) => ({ ...prev, [profileId]: "launched" }));
    } catch (err) {
      const error = normalizeAppError(err);
      if (error.code === "RDP_CLIENT_MISSING") setRdpClient(false);
      setRdpLaunch((prev) => ({ ...prev, [profileId]: "failed" }));
      setActiveBannerError(error);
    }
  }

  async function handleCopyEndpoint(endpoint: string) {
    try {
      await navigator.clipboard.writeText(endpoint);
      setCopiedEndpoint(endpoint);
    } catch {
      setActiveBannerError({
        code: "LOCAL_PERMISSION_DENIED",
        message:
          "Clipboard unavailable. Select and copy the endpoint shown in the profile.",
        retryable: true,
      });
    }
  }

  function handleEditHost(host: Host) {
    setHostForm({
      id: host.id,
      expectedVersion: host.version,
      displayName: host.displayName,
      address: host.address,
      environment: host.environment,
      groupId: host.groupId ?? "",
      tagName: host.tags[0]?.name ?? "",
    });
    setProfileForm((prev) => ({ ...prev, hostId: host.id }));
    setPanel("host");
  }

  async function handleOpenSessionTab(
    profileId: Id,
    kind: "terminal" | "sftp",
    existingTabId?: Id,
  ) {
    try {
      const response = await invokeIpc("ssh.connect", { profileId });
      const tabId = existingTabId ?? `${kind}-${profileId}-${Date.now()}`;
      const nextTab: WorkspaceTabRuntime = {
        id: tabId,
        kind,
        profileId,
        sessionId: response.sessionId,
        status: response.status,
        remotePath: ".",
        columns: 100,
        rows: 30,
      };
      setTabs((prev) => {
        if (existingTabId) {
          return prev.map((t) => (t.id === existingTabId ? nextTab : t));
        }
        return [...prev, nextTab];
      });
      setActiveTabId(tabId);
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleTrustDecision(
    decision: "reject" | "trust_once" | "trust_and_save",
  ) {
    if (!trustChallenge) {
      return;
    }
    const requestId = trustChallenge.requestId;
    setTrustChallenge(null);
    try {
      await invokeIpc("ssh.trust_decision", { requestId, decision });
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleSendTerminalCommand(rawBytes?: number[]) {
    if (!activeTab?.sessionId) {
      return;
    }
    const bytes = rawBytes ?? encodeTerminalInput(`${terminalCommandInput}\n`);
    try {
      await invokeIpc("ssh.write", {
        sessionId: activeTab.sessionId,
        bytes,
      });
      if (!rawBytes) {
        setTerminalCommandInput("");
      }
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleResizePty(columns: number, rows: number) {
    if (!activeTab?.sessionId) {
      return;
    }
    try {
      await invokeIpc("ssh.resize", {
        sessionId: activeTab.sessionId,
        columns,
        rows,
      });
      setTabs((prev) =>
        prev.map((tab) =>
          tab.id === activeTab.id ? { ...tab, columns, rows } : tab,
        ),
      );
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleDisconnectSession(sessionId: Id) {
    try {
      await invokeIpc("ssh.disconnect", { sessionId });
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleRefreshSftp(sessionId: Id, path: string) {
    try {
      const list = await invokeIpc("sftp.list", { sessionId, path });
      setSftpEntriesBySession((prev) => ({ ...prev, [sessionId]: list }));
      setTabs((prev) =>
        prev.map((t) =>
          t.sessionId === sessionId ? { ...t, remotePath: path } : t,
        ),
      );
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleCreateRemoteDirectory() {
    if (!activeTab?.sessionId || !newFolderName.trim()) {
      return;
    }
    const basePath =
      activeTab.remotePath === "."
        ? newFolderName.trim()
        : `${activeTab.remotePath.replace(/\/$/, "")}/${newFolderName.trim()}`;
    try {
      await invokeIpc("sftp.mutate", {
        sessionId: activeTab.sessionId,
        mutation: { action: "mkdir", path: basePath },
      });
      setNewFolderName("");
      await handleRefreshSftp(activeTab.sessionId, activeTab.remotePath);
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleUploadFile() {
    if (!activeTab) {
      return;
    }
    try {
      const grants = await invokeIpc("local_files.pick", {
        purpose: "upload_file",
        multiple: false,
      });
      const grant = grants[0];
      if (!grant) {
        return;
      }
      const remoteTarget =
        activeTab.remotePath === "."
          ? grant.displayName
          : `${activeTab.remotePath.replace(/\/$/, "")}/${grant.displayName}`;

      if (sftpConflictPolicy === "overwrite") {
        await requestDestructiveConfirmation(
          {
            action: "sftp.overwrite",
            transfer: {
              profileId: activeTab.profileId,
              direction: "upload",
              localGrantId: grant.id,
              remotePath: remoteTarget,
              conflictPolicy: "overwrite",
            },
          },
          `Overwrite remote file ${remoteTarget}`,
          async (confirmationToken) => {
            await invokeIpc("sftp.enqueue_transfer", {
              profileId: activeTab.profileId,
              direction: "upload",
              localGrantId: grant.id,
              remotePath: remoteTarget,
              conflictPolicy: "overwrite",
              confirmationToken,
            });
            const list = await invokeIpc("transfer.list", {});
            setTransfers(list);
          },
        );
      } else {
        await invokeIpc("sftp.enqueue_transfer", {
          profileId: activeTab.profileId,
          direction: "upload",
          localGrantId: grant.id,
          remotePath: remoteTarget,
          conflictPolicy: sftpConflictPolicy,
        });
        const list = await invokeIpc("transfer.list", {});
        setTransfers(list);
      }
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleDownloadFile(remotePath: string) {
    if (!activeTab) {
      return;
    }
    try {
      const grants = await invokeIpc("local_files.pick", {
        purpose: "download_directory",
        multiple: false,
      });
      const grant = grants[0];
      if (!grant) {
        return;
      }
      if (sftpConflictPolicy === "overwrite") {
        await requestDestructiveConfirmation(
          {
            action: "sftp.overwrite",
            transfer: {
              profileId: activeTab.profileId,
              direction: "download",
              localGrantId: grant.id,
              remotePath,
              conflictPolicy: "overwrite",
            },
          },
          `Overwrite local file when downloading ${remotePath}`,
          async (confirmationToken) => {
            await invokeIpc("sftp.enqueue_transfer", {
              profileId: activeTab.profileId,
              direction: "download",
              localGrantId: grant.id,
              remotePath,
              conflictPolicy: "overwrite",
              confirmationToken,
            });
            const list = await invokeIpc("transfer.list", {});
            setTransfers(list);
          },
        );
      } else {
        await invokeIpc("sftp.enqueue_transfer", {
          profileId: activeTab.profileId,
          direction: "download",
          localGrantId: grant.id,
          remotePath,
          conflictPolicy: sftpConflictPolicy,
        });
        const list = await invokeIpc("transfer.list", {});
        setTransfers(list);
      }
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleSaveLayoutSnapshot() {
    if (!activeWorkspaceId) {
      return;
    }
    try {
      await invokeIpc("layout.save", {
        workspaceId: activeWorkspaceId,
        name: "Default Layout",
        snapshot: {
          version: 1,
          tabs: tabs.map((t) => ({
            id: t.id,
            kind: t.kind,
            profileId: t.profileId,
          })),
          activeTabId,
        },
      });
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  function handleSearchKeyDown(event: ReactKeyboardEvent<HTMLInputElement>) {
    if (isImeComposingKeyEvent(event)) {
      return;
    }
    if (event.key === "Escape") {
      setSearchQuery("");
    }
  }

  function handleTerminalInputKeyDown(
    event: ReactKeyboardEvent<HTMLInputElement>,
  ) {
    if (isImeComposingKeyEvent(event)) {
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      void handleSendTerminalCommand();
    }
  }

  function handleSftpPathKeyDown(event: ReactKeyboardEvent<HTMLInputElement>) {
    if (isImeComposingKeyEvent(event)) {
      return;
    }
    if (event.key === "Enter" && activeTab?.sessionId) {
      event.preventDefault();
      void handleRefreshSftp(activeTab.sessionId, activeTab.remotePath);
    }
  }

  return (
    <div className="min-h-screen bg-background text-foreground">
      <ScrollbarAutohide />
      <div className="grid min-h-screen grid-cols-1 md:grid-cols-[180px_minmax(0,1fr)]">
        <nav
          className="min-w-0 border-b border-border bg-card p-4 md:border-r md:border-b-0"
          aria-label="Workspace navigation"
        >
          <div className="flex h-10 items-center gap-2 font-semibold mb-5">
            <Layers className="size-4 shrink-0" aria-hidden="true" />
            <span>Mac Remote Workspace</span>
          </div>
          <div className="grid grid-cols-3 gap-1 md:grid-cols-1">
            <Button
              variant="ghost"
              className="h-auto md:h-auto min-h-10 w-full justify-start gap-2 whitespace-nowrap rounded-md px-2 py-2 text-left md:px-3 wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium bg-secondary font-medium"
              onClick={() => {
                setSelectedGroupId("all");
                searchInputRef.current?.focus();
              }}
            >
              <Server />
              Hosts
            </Button>
            <Button
              variant="ghost"
              className="h-auto md:h-auto min-h-10 w-full justify-start gap-2 whitespace-nowrap rounded-md px-2 py-2 text-left md:px-3 wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium"
              onClick={() =>
                document
                  .getElementById("session-stage")
                  ?.scrollIntoView({ behavior: "smooth" })
              }
            >
              <Terminal />
              Sessions{" "}
              <span className="ml-auto hidden text-xs text-muted-foreground tabular-nums sm:inline">
                {activeSessionCount}
              </span>
            </Button>
            <Button
              variant="ghost"
              className="h-auto md:h-auto min-h-10 w-full justify-start gap-2 whitespace-nowrap rounded-md px-2 py-2 text-left md:px-3 wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium"
              onClick={() => {
                const fileTab = tabs.find((tab) => tab.kind === "sftp");
                if (fileTab) setActiveTabId(fileTab.id);
                else if (selectedProfile?.protocol === "ssh")
                  void handleOpenSessionTab(selectedProfile.id, "sftp");
                else
                  setActiveBannerError({
                    code: "INVALID_INPUT",
                    message: "Select an SSH profile to open SFTP.",
                    retryable: false,
                  });
              }}
            >
              <Folder />
              Files{" "}
              <span className="ml-auto hidden text-xs text-muted-foreground tabular-nums sm:inline">
                {activeTransferCount}
              </span>
            </Button>
          </div>
          <div className="hidden md:contents">
            <span className="mt-6 mb-3 block text-xs text-muted-foreground">
              GROUPS
            </span>
            <Button
              variant="ghost"
              className="h-auto md:h-auto min-h-10 w-full justify-start gap-2 whitespace-nowrap rounded-md px-2 py-2 text-left md:px-3 wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium"
              aria-pressed={selectedGroupId === "all"}
              onClick={() => setSelectedGroupId("all")}
            >
              <FolderTree />
              All hosts{" "}
              <span className="ml-auto hidden text-xs text-muted-foreground tabular-nums sm:inline">
                {hosts.length}
              </span>
            </Button>
            {groups.map((group) => (
              <Button
                key={group.id}
                variant="ghost"
                className="h-auto md:h-auto min-h-10 w-full justify-start gap-2 whitespace-nowrap rounded-md px-2 py-2 text-left md:px-3 wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium"
                aria-pressed={selectedGroupId === group.id}
                onClick={() => setSelectedGroupId(group.id)}
              >
                <Folder />
                {group.name}
              </Button>
            ))}
          </div>
          <div className="mt-4 grid grid-cols-2 gap-1 border-t border-border pt-4 md:mt-8 md:grid-cols-1">
            <Button
              variant="ghost"
              className="h-auto md:h-auto min-h-10 w-full justify-start gap-2 whitespace-nowrap rounded-md px-2 py-2 text-left md:px-3 wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium"
              onClick={() => setPanel("vault")}
            >
              <KeyRound />
              Credentials
            </Button>
            <Button
              variant="ghost"
              className="h-auto md:h-auto min-h-10 w-full justify-start gap-2 whitespace-nowrap rounded-md px-2 py-2 text-left md:px-3 wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium"
              onClick={() => setPanel("settings")}
            >
              <Settings />
              Settings
            </Button>
          </div>
        </nav>
        <div className="min-w-0 space-y-6 bg-canvas p-4 sm:p-6">
          <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
            <h1>Sessions</h1>
            <div className="flex flex-wrap items-center gap-3">
              <div className="w-full min-w-0 sm:w-44">
                <SelectField
                  aria-label="Active Workspace"
                  value={activeWorkspaceId ?? ""}
                  onValueChange={(value) => {
                    setActiveWorkspaceId(value || null);
                    setSelectedGroupId("all");
                    setSelectedHostId(null);
                    setHosts([]);
                    setGroups([]);
                    void refreshInventory(value || null).catch((err) =>
                      setActiveBannerError(normalizeAppError(err)),
                    );
                  }}
                >
                  {workspaces.length === 0 ? (
                    <option value="">No workspace</option>
                  ) : (
                    workspaces.map((ws) => (
                      <option key={ws.id} value={ws.id}>
                        {ws.name}
                      </option>
                    ))
                  )}
                </SelectField>
              </div>
              <span className="text-xs text-muted-foreground">
                Local storage · macOS Keychain
              </span>
            </div>
          </div>
          {!ipcReady && (
            <p className="text-pretty text-xs text-muted-foreground">
              Open the desktop app to manage saved hosts and connect. Browser
              preview has no native access.
            </p>
          )}
          <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-[280px_minmax(0,1fr)]">
            <aside
              className="min-w-0 rounded-lg border border-border bg-card p-4 sm:p-5"
              aria-label="Host inventory"
              aria-busy={inventoryLoading}
            >
              <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
                <h2 className="text-lg font-semibold">
                  Hosts{" "}
                  <span className="text-sm font-normal text-muted-foreground">
                    {filteredHosts.length}
                  </span>
                </h2>
                <Button
                  variant="default"
                  disabled={!activeWorkspaceId}
                  onClick={() => {
                    setHostForm({
                      displayName: "",
                      address: "",
                      environment: "development",
                      groupId: "",
                      tagName: "",
                    });
                    setProfileForm({
                      hostId: "",
                      protocol: "ssh",
                      port: 22,
                      username: "root",
                      authMethod: "password",
                      credentialRefId: "",
                      privateKeyGrant: null,
                    });
                    setPanel("host");
                  }}
                >
                  <Plus />
                  Add host
                </Button>
              </div>
              <div className="relative mb-4 [&_input]:pr-14">
                <Input
                  ref={searchInputRef}
                  type="search"
                  aria-label="Search hosts, addresses, usernames, or tags"
                  placeholder="Search hosts…"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  onKeyDown={handleSearchKeyDown}
                />
                <span className="pointer-events-none absolute top-3 right-3 text-xs text-muted-foreground md:top-2.5">
                  ⌘ K
                </span>
              </div>
              <div className="mb-4 md:hidden">
                <SelectField
                  aria-label="Host group filter"
                  value={selectedGroupId}
                  onValueChange={setSelectedGroupId}
                >
                  <option value="all">All hosts</option>
                  {groups.map((group) => (
                    <option key={group.id} value={group.id}>
                      {group.name}
                    </option>
                  ))}
                </SelectField>
              </div>

              {inventoryLoading ? (
                <div
                  className="py-6 text-sm text-muted-foreground"
                  role="status"
                >
                  <span>Loading hosts…</span>
                  <div className="mt-3 h-16 rounded-md bg-muted motion-safe:animate-pulse" />
                  <div className="mt-3 h-16 rounded-md bg-muted motion-safe:animate-pulse" />
                  <div className="mt-3 h-16 rounded-md bg-muted motion-safe:animate-pulse" />
                </div>
              ) : filteredHosts.length === 0 ? (
                <p className="py-6 text-sm text-muted-foreground">
                  {searchQuery || selectedGroupId !== "all" ? (
                    <>
                      No matching hosts.{" "}
                      <Button
                        variant="link"
                        onClick={() => {
                          setSearchQuery("");
                          setSelectedGroupId("all");
                        }}
                      >
                        Clear filters
                      </Button>
                    </>
                  ) : (
                    "No hosts in this workspace. Use Add host to get started."
                  )}
                </p>
              ) : (
                <ul className="m-0 grid list-none gap-1 p-0">
                  {filteredHosts.map((host) => (
                    <li key={host.id}>
                      <Button
                        variant="ghost"
                        className="h-auto md:h-auto min-h-20 w-full items-start justify-start gap-3 whitespace-normal rounded-md p-4 text-left hover:bg-accent aria-current:bg-secondary [&>svg]:mt-1"
                        aria-current={
                          selectedHost?.id === host.id ? "true" : undefined
                        }
                        onClick={() => {
                          setSelectedHostId(host.id);
                          setSelectedProfileId(host.profiles[0]?.id ?? null);
                        }}
                      >
                        {host.profiles.some(
                          (profile) => profile.protocol === "rdp",
                        ) ? (
                          <Monitor />
                        ) : (
                          <Terminal />
                        )}
                        <span className="grid min-w-0 flex-1 gap-0.5">
                          <strong className="font-medium wrap-anywhere">
                            {host.displayName}
                          </strong>
                          <span className="text-sm font-normal text-muted-foreground wrap-anywhere">
                            {host.address} ·{" "}
                            {[
                              ...new Set(
                                host.profiles.map((profile) =>
                                  profile.protocol.toUpperCase(),
                                ),
                              ),
                            ].join(" / ") || "No profile"}
                          </span>
                          <Badge className="mt-2 w-fit">
                            {host.environment}
                          </Badge>
                        </span>
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
            </aside>
            <main
              className="flex min-w-0 flex-col gap-4"
              aria-label="Session Workspace"
            >
              <div className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4 xl:flex-row xl:items-center xl:justify-between">
                <div
                  className="flex min-w-0 flex-wrap gap-2 text-sm text-muted-foreground"
                  role="tablist"
                  aria-label="Open Sessions"
                >
                  {tabs.length === 0 ? (
                    <span>No open session tabs</span>
                  ) : (
                    tabs.map((tab) => {
                      const ctx = profileLookup.get(tab.profileId);
                      const title = ctx
                        ? `${ctx.host.displayName} (${tab.kind.toUpperCase()})`
                        : `${tab.kind.toUpperCase()} (${tab.profileId})`;
                      return (
                        <Button
                          key={tab.id}
                          type="button"
                          role="tab"
                          aria-selected={tab.id === activeTabId}
                          className="h-auto md:h-auto min-h-10 max-w-full flex-wrap whitespace-normal border border-border bg-background text-foreground hover:bg-accent aria-selected:bg-accent aria-selected:font-medium [&>span:first-child]:wrap-anywhere"
                          onClick={() => setActiveTabId(tab.id)}
                        >
                          <span>{title}</span>
                          <Badge>{tab.status}</Badge>
                        </Button>
                      );
                    })
                  )}
                </div>
                <div className="flex flex-wrap items-center gap-3">
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => void handleSaveLayoutSnapshot()}
                  >
                    Save Layout
                  </Button>
                </div>
              </div>

              {activeBannerError && panel === null && (
                <div
                  className="flex flex-wrap items-center justify-between gap-3 rounded-md bg-destructive/10 px-4 py-3 text-destructive wrap-anywhere"
                  role="alert"
                >
                  <span>
                    <strong>[{activeBannerError.code}]</strong>{" "}
                    {activeBannerError.message}
                  </span>
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => setActiveBannerError(null)}
                  >
                    Dismiss
                  </Button>
                </div>
              )}

              {activeTabContext?.host.environment === "production" && (
                <div
                  className="flex flex-wrap items-center justify-between gap-3 rounded-md bg-production px-4 py-3 text-production-foreground wrap-anywhere"
                  role="status"
                >
                  <span>
                    PRODUCTION ENVIRONMENT WARNING — Connected target{" "}
                    {activeTabContext.host.displayName} (
                    {activeTabContext.host.address}) is marked PRODUCTION.
                    Verify all commands and file mutations.
                  </span>
                  <Badge variant="destructive">PRODUCTION</Badge>
                </div>
              )}

              <div className="min-w-0" id="session-stage">
                {!activeTab ? (
                  <div className="min-h-80 rounded-lg border border-border bg-terminal p-5 text-terminal-foreground [&_h2]:text-lg [&_p]:mt-2 [&_p]:max-w-[65ch] [&_div]:mt-4">
                    <p>
                      Select an SSH profile to open a terminal or browse files.
                    </p>
                  </div>
                ) : activeTab.status === "restored_disconnected" ? (
                  <div className="min-h-80 rounded-lg border border-border bg-terminal p-5 text-terminal-foreground [&_h2]:text-lg [&_p]:mt-2 [&_p]:max-w-[65ch] [&_div]:mt-4">
                    <h2>Restored tab placeholder — not connected</h2>
                    <p>
                      Saved workspace tabs never auto-connect on startup (FR-012
                      / TC-011). Click below to initiate a verified connection.
                    </p>
                    <div className="flex flex-wrap items-center gap-3">
                      <Button
                        type="button"
                        variant="default"
                        onClick={() =>
                          void handleOpenSessionTab(
                            activeTab.profileId,
                            activeTab.kind,
                            activeTab.id,
                          )
                        }
                      >
                        Connect Now
                      </Button>
                    </div>
                  </div>
                ) : activeTab.kind === "terminal" ? (
                  <div className="flex min-w-0 flex-col overflow-hidden rounded-lg border border-border bg-card">
                    <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border p-4">
                      <div>
                        <strong>
                          {activeTabContext?.host.displayName ?? "SSH Session"}
                        </strong>{" "}
                        • Status: <Badge>{activeTab.status}</Badge> • PTY:{" "}
                        {activeTab.columns}x{activeTab.rows}
                      </div>
                      <div className="grid grid-cols-1 gap-3 sm:flex sm:flex-wrap sm:items-center">
                        <Button
                          type="button"
                          variant="outline"
                          onClick={() => void handleResizePty(120, 36)}
                        >
                          Resize 120x36
                        </Button>
                        <Button
                          type="button"
                          variant="outline"
                          onClick={() =>
                            void handleOpenSessionTab(
                              activeTab.profileId,
                              "terminal",
                              activeTab.id,
                            )
                          }
                        >
                          Reconnect
                        </Button>
                        {activeTab.sessionId && (
                          <Button
                            type="button"
                            variant="ghost"
                            className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                            onClick={() =>
                              void handleDisconnectSession(activeTab.sessionId!)
                            }
                          >
                            Disconnect
                          </Button>
                        )}
                      </div>
                    </div>

                    <pre
                      className="m-0 max-h-[480px] min-h-80 overflow-auto bg-terminal p-5 font-mono text-sm leading-relaxed whitespace-pre-wrap text-terminal-foreground wrap-anywhere outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
                      tabIndex={0}
                      aria-label="SSH Terminal Output"
                    >
                      {(activeTab.sessionId &&
                        terminalBuffers[activeTab.sessionId]) ||
                        "Waiting for PTY stream output..."}
                    </pre>

                    <div className="flex flex-wrap items-center gap-3 border-t border-border p-4 [&_input]:min-w-36 [&_input]:flex-1">
                      <Input
                        type="text"
                        aria-label="SSH Terminal Command Input"
                        placeholder="Shell input…"
                        value={terminalCommandInput}
                        onChange={(e) =>
                          setTerminalCommandInput(e.target.value)
                        }
                        onKeyDown={handleTerminalInputKeyDown}
                      />
                      <Button
                        type="button"
                        variant="default"
                        onClick={() => void handleSendTerminalCommand()}
                      >
                        Send
                      </Button>
                      <Button
                        type="button"
                        variant="outline"
                        onClick={() => void handleSendTerminalCommand([3])}
                      >
                        Send Ctrl+C
                      </Button>
                    </div>
                  </div>
                ) : (
                  <div className="flex min-w-0 flex-col gap-4 rounded-lg border border-border bg-card p-4 sm:p-5">
                    <div className="grid min-w-0 gap-3 [&>div]:min-w-0">
                      <Input
                        type="text"
                        className="min-w-0"
                        aria-label="Remote SFTP Directory Path"
                        value={activeTab.remotePath}
                        onChange={(e) =>
                          setTabs((prev) =>
                            prev.map((t) =>
                              t.id === activeTab.id
                                ? { ...t, remotePath: e.target.value }
                                : t,
                            ),
                          )
                        }
                        onKeyDown={handleSftpPathKeyDown}
                      />
                      <div className="flex flex-wrap items-center gap-3">
                        {activeTab.sessionId && (
                          <Button
                            type="button"
                            variant="outline"
                            onClick={() =>
                              void handleRefreshSftp(
                                activeTab.sessionId!,
                                activeTab.remotePath,
                              )
                            }
                          >
                            List Directory
                          </Button>
                        )}
                        <Input
                          type="text"
                          aria-label="New Remote Folder Name"
                          placeholder="New folder..."
                          value={newFolderName}
                          onChange={(e) => setNewFolderName(e.target.value)}
                        />
                        <Button
                          type="button"
                          variant="outline"
                          onClick={() => void handleCreateRemoteDirectory()}
                        >
                          New Folder
                        </Button>
                        <SelectField
                          aria-label="Transfer Conflict Policy"
                          value={sftpConflictPolicy}
                          onValueChange={(value) =>
                            setSftpConflictPolicy(
                              value as "rename" | "skip" | "overwrite",
                            )
                          }
                        >
                          <option value="rename">Conflict: Auto-Rename</option>
                          <option value="skip">Conflict: Skip Existing</option>
                          <option value="overwrite">
                            Conflict: Overwrite (Confirm)
                          </option>
                        </SelectField>
                        <Button
                          type="button"
                          variant="default"
                          onClick={() => void handleUploadFile()}
                        >
                          Upload File
                        </Button>
                      </div>
                    </div>

                    <Table
                      className="min-w-[640px]"
                      aria-label="Remote SFTP Files"
                    >
                      <TableHeader>
                        <TableRow>
                          <TableHead>Name</TableHead>
                          <TableHead>Kind</TableHead>
                          <TableHead>Size</TableHead>
                          <TableHead>Permissions</TableHead>
                          <TableHead>Modified</TableHead>
                          <TableHead>Actions</TableHead>
                        </TableRow>
                      </TableHeader>
                      <TableBody>
                        {(!activeTab.sessionId ||
                          !sftpEntriesBySession[activeTab.sessionId]
                            ?.length) && (
                          <TableRow>
                            <TableCell
                              colSpan={6}
                              className="py-6 text-muted-foreground"
                            >
                              No files listed. Use List Directory to refresh.
                            </TableCell>
                          </TableRow>
                        )}
                        {(
                          (activeTab.sessionId &&
                            sftpEntriesBySession[activeTab.sessionId]) ||
                          []
                        ).map((entry) => (
                          <TableRow key={entry.path}>
                            <TableCell>{entry.name}</TableCell>
                            <TableCell>
                              {entry.kind === "symlink" ? (
                                <Badge variant="warning">
                                  SYMLINK (NO RECURSE)
                                </Badge>
                              ) : (
                                entry.kind
                              )}
                            </TableCell>
                            <TableCell>
                              {entry.size !== null ? `${entry.size} B` : "—"}
                            </TableCell>
                            <TableCell>{entry.permissions ?? "—"}</TableCell>
                            <TableCell>{entry.modifiedAt ?? "—"}</TableCell>
                            <TableCell>
                              <div className="flex flex-wrap items-center gap-3">
                                {entry.kind === "file" && (
                                  <Button
                                    type="button"
                                    variant="outline"
                                    onClick={() =>
                                      void handleDownloadFile(entry.path)
                                    }
                                  >
                                    Download
                                  </Button>
                                )}
                                {activeTab.sessionId && (
                                  <Button
                                    type="button"
                                    variant="ghost"
                                    className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                                    onClick={() =>
                                      void requestDestructiveConfirmation(
                                        {
                                          action: "sftp.delete",
                                          sessionId: activeTab.sessionId!,
                                          path: entry.path,
                                        },
                                        `Delete remote entry ${entry.path}`,
                                        async (confirmationToken) => {
                                          await invokeIpc("sftp.mutate", {
                                            sessionId: activeTab.sessionId!,
                                            mutation: {
                                              action: "delete",
                                              path: entry.path,
                                              confirmationToken,
                                            },
                                          });
                                          await handleRefreshSftp(
                                            activeTab.sessionId!,
                                            activeTab.remotePath,
                                          );
                                        },
                                      )
                                    }
                                  >
                                    Delete
                                  </Button>
                                )}
                              </div>
                            </TableCell>
                          </TableRow>
                        ))}
                      </TableBody>
                    </Table>
                  </div>
                )}
              </div>
              <section
                className="rounded-lg border border-border bg-card p-4 sm:p-5"
                aria-label="Transfers"
              >
                <h2 className="text-lg font-semibold">
                  Transfers{" "}
                  <span className="text-sm font-normal text-muted-foreground">
                    {transfers.length}
                  </span>
                </h2>
                {transfers.length > 0 && (
                  <Table
                    className="min-w-[640px]"
                    aria-label="SFTP Transfer Queue"
                  >
                    <TableHeader>
                      <TableRow>
                        <TableHead>Direction</TableHead>
                        <TableHead>Remote Path</TableHead>
                        <TableHead>Status</TableHead>
                        <TableHead>Progress</TableHead>
                        <TableHead>Action</TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {transfers.map((job) => (
                        <TableRow key={job.id}>
                          <TableCell>{job.direction.toUpperCase()}</TableCell>
                          <TableCell>{job.remotePath}</TableCell>
                          <TableCell>
                            <Badge>{job.status}</Badge>
                            {job.errorCode ? ` (${job.errorCode})` : ""}
                          </TableCell>
                          <TableCell>
                            {job.bytesTransferred} /{" "}
                            {job.bytesTotal ?? "unknown"} B
                          </TableCell>
                          <TableCell>
                            {(job.status === "running" ||
                              job.status === "validating" ||
                              job.status === "created") && (
                              <Button
                                type="button"
                                variant="ghost"
                                className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                                onClick={() =>
                                  void invokeIpc("sftp.cancel_transfer", {
                                    jobId: job.id,
                                  }).catch((error) =>
                                    setActiveBannerError(
                                      normalizeAppError(error),
                                    ),
                                  )
                                }
                              >
                                Cancel
                              </Button>
                            )}
                          </TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                )}
                {transfers.length === 0 && (
                  <p className="py-6 text-sm text-muted-foreground">
                    No active transfers.
                  </p>
                )}
              </section>
              {selectedHost && (
                <section
                  className="min-w-0 rounded-lg border border-border bg-card p-4 sm:p-5 [&>[data-slot=select-trigger]]:mt-4"
                  aria-label="Selected host profile"
                >
                  <div className="flex flex-wrap items-center justify-between gap-3 [&_h2]:wrap-anywhere">
                    <div>
                      <h2>{selectedHost.displayName}</h2>
                    </div>
                    {selectedHost.environment === "production" && (
                      <Badge variant="destructive">PRODUCTION</Badge>
                    )}
                  </div>
                  {selectedHost.profiles.length > 1 && (
                    <SelectField
                      aria-label="Connection profile"
                      value={selectedProfile?.id ?? ""}
                      onValueChange={setSelectedProfileId}
                    >
                      {selectedHost.profiles.map((profile) => (
                        <option key={profile.id} value={profile.id}>
                          {profile.protocol.toUpperCase()} · {profile.username}{" "}
                          · {profile.port}
                        </option>
                      ))}
                    </SelectField>
                  )}
                  <dl className="my-6 grid grid-cols-2 gap-4 [&_dt]:text-muted-foreground [&_dd]:mt-1 [&_dd]:min-w-0 [&_dd]:select-text [&_dd]:wrap-anywhere">
                    {selectedProfile && (
                      <>
                        <div>
                          <dt>Profile</dt>
                          <dd>
                            {selectedProfile.protocol.toUpperCase()} ·{" "}
                            {selectedProfile.port}
                          </dd>
                        </div>
                        <div>
                          <dt>Username</dt>
                          <dd>{selectedProfile.username}</dd>
                        </div>
                        <div>
                          <dt>Authentication</dt>
                          <dd>
                            {selectedProfile.authMethod.replace(/_/g, " ")}
                          </dd>
                        </div>
                      </>
                    )}
                  </dl>
                  {selectedProfile?.protocol === "rdp" ? (
                    <>
                      <p className="mb-4 rounded-md bg-warning px-3 py-3 text-xs text-warning-foreground">
                        Sign in inside Windows App. This app cannot track the
                        external connection.
                      </p>
                      <Button
                        className="w-full"
                        disabled={
                          rdpLaunch[selectedProfile.id] === "launching" ||
                          !ipcReady
                        }
                        onClick={() => void handleLaunchRdp(selectedProfile.id)}
                      >
                        <ExternalLink />
                        {rdpLaunch[selectedProfile.id] === "launching"
                          ? "Opening Windows App…"
                          : "Open in Windows App"}
                      </Button>
                      <p
                        className="mt-2 mb-3 text-xs text-muted-foreground"
                        role="status"
                      >
                        {rdpLaunch[selectedProfile.id] === "launched"
                          ? "Windows App launched · connection status unavailable"
                          : rdpLaunch[selectedProfile.id] === "failed"
                            ? "Launch failed. Copy the endpoint or check Settings."
                            : rdpClient === false
                              ? "Windows App not found. Install it in Applications, or copy the endpoint."
                              : "External RDP client"}
                      </p>
                      <Button
                        variant="outline"
                        onClick={() =>
                          void handleCopyEndpoint(
                            `${selectedHost.address.includes(":") ? `[${selectedHost.address}]` : selectedHost.address}:${selectedProfile.port}`,
                          )
                        }
                      >
                        <Copy />
                        {copiedEndpoint ===
                        `${selectedHost.address.includes(":") ? `[${selectedHost.address}]` : selectedHost.address}:${selectedProfile.port}`
                          ? "Copied"
                          : "Copy endpoint"}
                      </Button>
                    </>
                  ) : selectedProfile ? (
                    <div className="flex flex-wrap items-center gap-3">
                      <Button
                        disabled={!ipcReady}
                        onClick={() =>
                          void handleOpenSessionTab(
                            selectedProfile.id,
                            "terminal",
                          )
                        }
                      >
                        <Terminal />
                        Connect SSH
                      </Button>
                      <Button
                        variant="outline"
                        disabled={!ipcReady}
                        onClick={() =>
                          void handleOpenSessionTab(selectedProfile.id, "sftp")
                        }
                      >
                        <Folder />
                        Open SFTP
                      </Button>
                    </div>
                  ) : (
                    <p className="text-muted-foreground">
                      No connection profile. Edit this host to attach SSH or
                      Windows RDP.
                    </p>
                  )}
                  <div className="mt-4 flex flex-wrap items-center gap-3">
                    <Button
                      variant="outline"
                      onClick={() => handleEditHost(selectedHost)}
                    >
                      Edit host / profiles
                    </Button>
                    <Button
                      variant="ghost"
                      className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                      onClick={() =>
                        void requestDestructiveConfirmation(
                          { action: "host.delete", hostId: selectedHost.id },
                          `Delete host ${selectedHost.displayName} (${selectedHost.address})`,
                          async (confirmationToken) => {
                            await invokeIpc("host.delete", {
                              hostId: selectedHost.id,
                              confirmationToken,
                            });
                            await refreshInventory(activeWorkspaceId);
                          },
                        )
                      }
                    >
                      Delete host
                    </Button>
                  </div>
                </section>
              )}
            </main>
          </div>
        </div>
      </div>

      {/* Host Key Trust Verification Dialog (TC-004 / SEC-003) */}
      <Dialog
        open={Boolean(trustChallenge)}
        onOpenChange={(open) => {
          if (!open) void handleTrustDecision("reject");
        }}
      >
        <DialogContent aria-describedby="trust-description">
          {trustChallenge && (
            <div className="grid min-w-0 gap-4">
              <DialogTitle id="trust-dialog-title">
                Verify Unknown SSH Host Key Fingerprint
              </DialogTitle>
              <p id="trust-description">
                Authentication is blocked until you verify the SSH host key for{" "}
                <strong>
                  {trustChallenge.endpoint}:{trustChallenge.port}
                </strong>
                .
              </p>
              <div className="rounded-md bg-secondary p-3 font-mono text-xs leading-relaxed wrap-anywhere">
                <div>Algorithm: {trustChallenge.keyAlgorithm}</div>
                <div>Fingerprint: {trustChallenge.fingerprintSha256}</div>
                <div>Expires: {trustChallenge.expiresAt}</div>
              </div>
              <div className="flex flex-wrap items-center gap-3">
                <Button
                  type="button"
                  variant="ghost"
                  className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                  autoFocus
                  onClick={() => void handleTrustDecision("reject")}
                >
                  Reject Connection
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => void handleTrustDecision("trust_once")}
                >
                  Trust Once (Session Only)
                </Button>
                <Button
                  type="button"
                  variant="default"
                  onClick={() => void handleTrustDecision("trust_and_save")}
                >
                  Trust & Pin Host Key
                </Button>
              </div>
            </div>
          )}
        </DialogContent>
      </Dialog>

      {/* Destructive Action Confirmation Dialog (FR-002 / FR-011 / FR-025) */}
      <Dialog
        open={Boolean(pendingConfirmation)}
        onOpenChange={(open) => {
          if (!open) setPendingConfirmation(null);
        }}
      >
        <DialogContent aria-describedby="confirm-description">
          {pendingConfirmation && (
            <div className="grid min-w-0 gap-4">
              <DialogTitle id="confirm-dialog-title">
                Confirm Destructive Operation
              </DialogTitle>
              <p id="confirm-description">{pendingConfirmation.description}</p>
              <div className="rounded-md bg-secondary p-3 font-mono text-xs leading-relaxed wrap-anywhere">
                <div>Action: {pendingConfirmation.challenge.action}</div>
                <div>Summary: {pendingConfirmation.challenge.summary}</div>
              </div>
              <div className="flex flex-wrap items-center gap-3">
                <Button
                  type="button"
                  variant="outline"
                  autoFocus
                  onClick={() => setPendingConfirmation(null)}
                >
                  Cancel
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                  onClick={() => {
                    const current = pendingConfirmation;
                    setPendingConfirmation(null);
                    if (current.onConfirm) {
                      void current
                        .onConfirm(current.challenge.confirmationToken)
                        .catch((err) =>
                          setActiveBannerError(normalizeAppError(err)),
                        );
                    }
                  }}
                >
                  Confirm Action
                </Button>
              </div>
            </div>
          )}
        </DialogContent>
      </Dialog>
      <Dialog
        open={panel !== null}
        onOpenChange={(open) => {
          if (!open) {
            setPanel(null);
            setVaultForm((prev) => ({ ...prev, value: "" }));
          }
        }}
      >
        <DialogContent className="max-h-[88dvh] overflow-y-auto sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>
              {panel === "host"
                ? "Host & connection profiles"
                : panel === "vault"
                  ? "Credentials"
                  : "Settings"}
            </DialogTitle>
            <DialogDescription>
              {panel === "host"
                ? "Save a host, then attach its connection profile."
                : panel === "vault"
                  ? "Secrets stay in macOS Keychain. Profiles store only references."
                  : "Local workspaces and external RDP client."}
            </DialogDescription>
          </DialogHeader>
          {activeBannerError && (
            <div
              className="flex flex-wrap items-center justify-between gap-3 rounded-md bg-destructive/10 px-4 py-3 text-destructive wrap-anywhere"
              role="alert"
            >
              <span>{activeBannerError.message}</span>
              <Button
                variant="outline"
                onClick={() => setActiveBannerError(null)}
              >
                Dismiss
              </Button>
            </div>
          )}
          {panel === "host" && (
            <>
              {" "}
              <section className="min-w-0" aria-labelledby="host-form-heading">
                <div className="mb-4">
                  <h3 id="host-form-heading">
                    {hostForm.id ? "Edit host" : "Create host"}
                  </h3>
                </div>
                <div className="grid gap-4">
                  <label className="grid gap-2 [&>span]:text-sm [&>span]:font-medium">
                    <span>Host Display Name</span>
                    <Input
                      type="text"
                      aria-label="Host Display Name"
                      placeholder="Display name (e.g. Prod Bastion)"
                      value={hostForm.displayName}
                      onChange={(e) =>
                        setHostForm((prev) => ({
                          ...prev,
                          displayName: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <label className="grid gap-2 [&>span]:text-sm [&>span]:font-medium">
                    <span>Host Address</span>
                    <Input
                      type="text"
                      aria-label="Host Address"
                      placeholder="Hostname or IP (e.g. 10.0.1.15)"
                      value={hostForm.address}
                      onChange={(e) =>
                        setHostForm((prev) => ({
                          ...prev,
                          address: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <SelectField
                    aria-label="Host group"
                    value={hostForm.groupId}
                    onValueChange={(value) =>
                      setHostForm((prev) => ({ ...prev, groupId: value }))
                    }
                  >
                    <option value="">No group</option>
                    {groups.map((group) => (
                      <option key={group.id} value={group.id}>
                        {group.name}
                      </option>
                    ))}
                  </SelectField>
                  <SelectField
                    aria-label="Host Environment"
                    value={hostForm.environment}
                    onValueChange={(value) =>
                      setHostForm((prev) => ({
                        ...prev,
                        environment: value as Environment,
                      }))
                    }
                  >
                    <option value="development">Development</option>
                    <option value="staging">Staging</option>
                    <option value="production">Production (High Risk)</option>
                  </SelectField>
                  <label className="grid gap-2 [&>span]:text-sm [&>span]:font-medium">
                    <span>Host Tag</span>
                    <Input
                      type="text"
                      aria-label="Host Tag"
                      placeholder="Optional tag (e.g. bastion)"
                      value={hostForm.tagName}
                      onChange={(e) =>
                        setHostForm((prev) => ({
                          ...prev,
                          tagName: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <Button
                    type="button"
                    variant={profileForm.hostId ? "outline" : "default"}
                    disabled={
                      !ipcReady ||
                      !hostForm.displayName.trim() ||
                      !hostForm.address.trim()
                    }
                    onClick={() => void handleSaveHost()}
                  >
                    {hostForm.id ? "Save Host Update" : "Save Host"}
                  </Button>
                </div>

                <hr className="my-3 border-border" />

                <div className="grid gap-4">
                  <SelectField
                    aria-label="Profile Target Host"
                    value={profileForm.hostId}
                    onValueChange={(value) =>
                      setProfileForm((prev) => ({ ...prev, hostId: value }))
                    }
                  >
                    <option value="">Select target host...</option>
                    {hosts.map((h) => (
                      <option key={h.id} value={h.id}>
                        {h.displayName} ({h.address})
                      </option>
                    ))}
                  </SelectField>
                  <SelectField
                    aria-label="Profile protocol"
                    value={profileForm.protocol}
                    onValueChange={(value) =>
                      setProfileForm((prev) => ({
                        ...prev,
                        protocol: value as Protocol,
                        port: value === "rdp" ? 3389 : 22,
                        username: value === "rdp" ? "Administrator" : "root",
                        authMethod: value === "rdp" ? "external" : "password",
                        credentialRefId: "",
                        privateKeyGrant: null,
                      }))
                    }
                  >
                    <option value="ssh">SSH / SFTP</option>
                    <option value="rdp">Windows RDP</option>
                  </SelectField>
                  <label className="grid gap-2 [&>span]:text-sm [&>span]:font-medium">
                    <span>Profile Username</span>
                    <Input
                      type="text"
                      aria-label="Profile Username"
                      placeholder="Username"
                      value={profileForm.username}
                      onChange={(e) =>
                        setProfileForm((prev) => ({
                          ...prev,
                          username: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <label className="grid gap-2 [&>span]:text-sm [&>span]:font-medium">
                    <span>Profile Port</span>
                    <Input
                      type="number"
                      aria-label="Profile Port"
                      placeholder="Port (1-65535)"
                      min={1}
                      max={65535}
                      value={profileForm.port}
                      onChange={(e) =>
                        setProfileForm((prev) => ({
                          ...prev,
                          port: Number(e.target.value),
                        }))
                      }
                    />
                  </label>
                  {profileForm.protocol === "ssh" && (
                    <>
                      <SelectField
                        aria-label="SSH Auth Method"
                        value={profileForm.authMethod}
                        onValueChange={(value) =>
                          setProfileForm((prev) => ({
                            ...prev,
                            authMethod: value as AuthMethod,
                          }))
                        }
                      >
                        <option value="password">
                          Password (Keychain Ref)
                        </option>
                        <option value="private_key">Private Key File</option>
                        <option value="ssh_agent">macOS SSH Agent</option>
                      </SelectField>

                      {profileForm.authMethod !== "ssh_agent" && (
                        <SelectField
                          aria-label="Keychain Credential Reference"
                          value={profileForm.credentialRefId}
                          onValueChange={(value) =>
                            setProfileForm((prev) => ({
                              ...prev,
                              credentialRefId: value,
                            }))
                          }
                        >
                          <option value="">
                            No Keychain reference selected
                          </option>
                          {credentials.map((cred) => (
                            <option key={cred.id} value={cred.id}>
                              {cred.label} ({cred.kind})
                            </option>
                          ))}
                        </SelectField>
                      )}

                      {profileForm.authMethod === "private_key" && (
                        <div className="flex flex-wrap items-center gap-3">
                          <Button
                            type="button"
                            variant="outline"
                            onClick={() => void handlePickPrivateKey()}
                          >
                            Pick Key File
                          </Button>
                          <span>
                            {profileForm.privateKeyGrant
                              ? profileForm.privateKeyGrant.displayName
                              : "No key file selected"}
                          </span>
                        </div>
                      )}
                    </>
                  )}
                  {profileForm.protocol === "rdp" && (
                    <p className="text-muted-foreground">
                      Windows App handles sign-in. Passwords and keys are never
                      handed to the RDP client.
                    </p>
                  )}
                  <Button
                    type="button"
                    variant="default"
                    disabled={
                      !ipcReady ||
                      !profileForm.hostId ||
                      !profileForm.username.trim()
                    }
                    onClick={() => void handleSaveProfile()}
                  >
                    {profileForm.protocol === "rdp"
                      ? "Attach RDP profile"
                      : "Attach SSH profile"}
                  </Button>
                </div>
                <div className="space-y-3">
                  {hosts
                    .find((host) => host.id === profileForm.hostId)
                    ?.profiles.map((profile) => (
                      <div
                        className="flex flex-wrap items-center justify-between gap-3 border-b border-border py-3 wrap-anywhere [&>span]:min-w-0"
                        key={profile.id}
                      >
                        <span>
                          {profile.protocol.toUpperCase()} · {profile.username}:
                          {profile.port}
                        </span>
                        <Button
                          variant="ghost"
                          className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                          onClick={() =>
                            void requestDestructiveConfirmation(
                              {
                                action: "profile.delete",
                                profileId: profile.id,
                              },
                              `Delete ${profile.protocol.toUpperCase()} profile ${profile.username}:${profile.port}`,
                              async (confirmationToken) => {
                                await invokeIpc("profile.delete", {
                                  profileId: profile.id,
                                  confirmationToken,
                                });
                                await refreshInventory(activeWorkspaceId);
                              },
                            )
                          }
                        >
                          Remove
                        </Button>
                      </div>
                    ))}
                </div>
              </section>
            </>
          )}
          {panel === "vault" && (
            <>
              {" "}
              <section className="min-w-0" aria-labelledby="vault-heading">
                <div className="mb-4">
                  <h3 id="vault-heading">
                    macOS Keychain Vault ({credentials.length})
                  </h3>
                </div>
                <ul className="mb-4 list-none p-0">
                  {credentials.map((cred) => (
                    <li
                      key={cred.id}
                      className="flex flex-wrap items-center justify-between gap-3 border-b border-border py-3 wrap-anywhere [&>span]:min-w-0"
                    >
                      <span>
                        <strong>{cred.label}</strong> ({cred.kind} • opaque ref)
                      </span>
                      <Button
                        type="button"
                        variant="ghost"
                        className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                        onClick={() =>
                          void requestDestructiveConfirmation(
                            {
                              action: "credentials.remove",
                              credentialRefId: cred.id,
                            },
                            `Delete Keychain secret "${cred.label}"`,
                            async (confirmationToken) => {
                              await invokeIpc("credentials.remove", {
                                credentialRefId: cred.id,
                                confirmationToken,
                              });
                              await refreshInventory(activeWorkspaceId);
                            },
                          )
                        }
                      >
                        Remove
                      </Button>
                    </li>
                  ))}
                </ul>
                <div className="mt-2 grid gap-4">
                  <SelectField
                    aria-label="Credential Secret Kind"
                    value={vaultForm.kind}
                    onValueChange={(value) =>
                      setVaultForm((prev) => ({
                        ...prev,
                        kind: value as CredentialKind,
                      }))
                    }
                  >
                    <option value="password">SSH Password</option>
                    <option value="key_passphrase">
                      Private Key Passphrase
                    </option>
                  </SelectField>
                  <label className="grid gap-2 [&>span]:text-sm [&>span]:font-medium">
                    <span>Credential Label</span>
                    <Input
                      type="text"
                      aria-label="Credential Label"
                      placeholder="Keychain label (e.g. Ops Bastion Pass)"
                      value={vaultForm.label}
                      onChange={(e) =>
                        setVaultForm((prev) => ({
                          ...prev,
                          label: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <label className="grid gap-2 [&>span]:text-sm [&>span]:font-medium">
                    <span>Secret value</span>
                    <Input
                      type="password"
                      autoComplete="new-password"
                      aria-label="Secret Value"
                      placeholder="Secret value (stored only in macOS Keychain)"
                      value={vaultForm.value}
                      onChange={(e) =>
                        setVaultForm((prev) => ({
                          ...prev,
                          value: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => void handleStoreCredential()}
                  >
                    Store in Keychain
                  </Button>
                </div>
              </section>
            </>
          )}
          {panel === "settings" && (
            <>
              <div className="grid gap-3 py-4 [&_label]:font-medium">
                <h3>Windows RDP</h3>
                <p>
                  {rdpClient === null
                    ? "Client detection runs in the desktop app."
                    : rdpClient
                      ? "Windows App is available."
                      : "Windows App not found. Install it in /Applications or ~/Applications."}
                </p>
                <p className="text-muted-foreground">
                  Open Windows App to sign in. An external session is reported
                  as launched, never connected. If launch fails, copy the
                  endpoint from the selected profile.
                </p>
              </div>
              <div className="grid gap-3 py-4 [&_label]:font-medium">
                <h3>Workspaces</h3>
                <label htmlFor="new-workspace">New workspace</label>
                <Input
                  id="new-workspace"
                  aria-label="New Workspace Name"
                  value={newWorkspaceName}
                  onChange={(e) => setNewWorkspaceName(e.target.value)}
                />
                <Button
                  variant="outline"
                  onClick={() => void handleCreateWorkspace()}
                >
                  Add workspace
                </Button>
              </div>
              <div className="grid gap-3 py-4 [&_label]:font-medium">
                <h3>Host groups</h3>
                <label htmlFor="new-group">New group</label>
                <Input
                  id="new-group"
                  aria-label="New Host Group Name"
                  value={newGroupName}
                  onChange={(e) => setNewGroupName(e.target.value)}
                />
                <Button
                  variant="outline"
                  onClick={() => void handleCreateGroup()}
                >
                  Add group
                </Button>
              </div>
            </>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
