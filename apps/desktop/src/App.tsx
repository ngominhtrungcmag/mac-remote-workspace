import { TerminalOutput } from "./components/TerminalOutput";
import { LanguageProvider, useLanguage } from "./Language";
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
import { InlineCredential } from "./components/InlineCredential";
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
  type SessionStatusChangedEvent,
  type SessionSummary,
  type TransferSummary,
  type TunnelSummary,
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

function WorkspaceApp({ initialState }: { initialState?: AppInitialState }) {
  const { language, setLanguage, t } = useLanguage();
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
  const [tunnelsBySession, setTunnelsBySession] = useState<
    Record<Id, TunnelSummary[]>
  >({});
  const [tunnelFormOpen, setTunnelFormOpen] = useState(false);
  const [tunnelStarting, setTunnelStarting] = useState(false);
  const [tunnelForm, setTunnelForm] = useState({
    localPort: "",
    remoteHost: "",
    remotePort: "",
  });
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
  const pendingConnections = useRef(0);
  const earlySessionEvents = useRef(new Map<Id, SessionStatusChangedEvent>());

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
          if (pendingConnections.current > 0) earlySessionEvents.current.set(evt.sessionId, evt);
          console.info("[SSH] session status", { sessionId: evt.sessionId, status: evt.status, errorCode: evt.error?.code });
          setTabs((prev) =>
            prev.map((tab) =>
              tab.sessionId === evt.sessionId
                ? { ...tab, status: evt.status, error: evt.error }
                : tab,
            ),
          );
          if (evt.status !== "connected") {
            setTunnelsBySession((prev) => {
              if (!prev[evt.sessionId]) return prev;
              const next = { ...prev };
              delete next[evt.sessionId];
              return next;
            });
          }
          if (evt.error) {
            setActiveBannerError(evt.error);
          }
        }),
      );
      unlisteners.push(
        await listenIpcEvent("ssh.hostTrustRequired", (challenge) => {
          console.info("[SSH] host trust required", { sessionId: challenge.sessionId });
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
              message: `${t("System notification:")} ${evt.code}`,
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
    pendingConnections.current++;
    try {
      const replacedSession = existingTabId
        ? tabs.find((tab) => tab.id === existingTabId)?.sessionId
        : null;
      if (replacedSession) {
        await invokeIpc("ssh.disconnect", { sessionId: replacedSession });
        setTunnelsBySession((prev) => {
          const next = { ...prev };
          delete next[replacedSession];
          return next;
        });
      }
      console.info("[SSH] connect requested", { profileId, kind });
      const response = await invokeIpc("ssh.connect", { profileId });
      const earlyEvent = earlySessionEvents.current.get(response.sessionId);
      earlySessionEvents.current.delete(response.sessionId);
      console.info("[SSH] connect accepted", { sessionId: response.sessionId, operationId: response.operationId, status: response.status });
      const tabId = existingTabId ?? `${kind}-${profileId}-${Date.now()}`;
      const nextTab: WorkspaceTabRuntime = {
        id: tabId,
        kind,
        profileId,
        sessionId: response.sessionId,
        status: earlyEvent?.status ?? response.status,
        error: earlyEvent?.error,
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
      console.error("[SSH] connect request failed", { errorCode: normalizeAppError(err).code });
      setActiveBannerError(normalizeAppError(err));
    } finally {
      pendingConnections.current--;
      if (pendingConnections.current === 0) earlySessionEvents.current.clear();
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
      setTunnelsBySession((prev) => {
        const next = { ...prev };
        delete next[sessionId];
        return next;
      });
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    }
  }

  async function handleStartTunnel() {
    if (!activeTab?.sessionId) return;
    const localPort = Number(tunnelForm.localPort);
    const remotePort = Number(tunnelForm.remotePort);
    if (
      !tunnelForm.remoteHost.trim() ||
      !Number.isInteger(localPort) ||
      localPort < 1 ||
      localPort > 65535 ||
      !Number.isInteger(remotePort) ||
      remotePort < 1 ||
      remotePort > 65535
    ) {
      setActiveBannerError({
        code: "INVALID_INPUT",
        message: "Enter a destination host and ports from 1 to 65535.",
        retryable: false,
      });
      return;
    }
    const sessionId = activeTab.sessionId;
    setTunnelStarting(true);
    try {
      const tunnel = await invokeIpc("ssh.tunnel_start", {
        sessionId,
        localPort,
        remoteHost: tunnelForm.remoteHost.trim(),
        remotePort,
      });
      setTunnelsBySession((prev) => ({
        ...prev,
        [sessionId]: [...(prev[sessionId] ?? []), tunnel],
      }));
      setTunnelForm({ localPort: "", remoteHost: "", remotePort: "" });
      setTunnelFormOpen(false);
    } catch (err) {
      setActiveBannerError(normalizeAppError(err));
    } finally {
      setTunnelStarting(false);
    }
  }

  async function handleStopTunnel(sessionId: Id, tunnelId: Id) {
    try {
      await invokeIpc("ssh.tunnel_stop", { sessionId, tunnelId });
      setTunnelsBySession((prev) => ({
        ...prev,
        [sessionId]: (prev[sessionId] ?? []).filter(
          (tunnel) => tunnel.id !== tunnelId,
        ),
      }));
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
          `${t("Overwrite remote file")} ${remoteTarget}`,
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
          `${t("Overwrite local file when downloading")} ${remotePath}`,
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
      <div className="grid min-h-screen grid-cols-1 md:grid-cols-[168px_minmax(0,1fr)]">
        <nav
          className="min-w-0 border-b border-border bg-card p-2 md:border-r md:border-b-0 flex flex-col"
          aria-label={t("Workspace navigation")}
        >
          <div className="flex h-8 items-center gap-2 font-semibold text-xs mb-3 px-1">
            <Layers className="size-3.5 shrink-0" aria-hidden="true" />
            <span className="truncate">Mac Remote Workspace</span>
          </div>
          <div className="grid grid-cols-3 gap-1 md:grid-cols-1">
            <Button
              variant="ghost"
              className="h-7 w-full justify-start gap-2 whitespace-normal rounded px-2 text-left wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium bg-secondary font-medium text-xs"
              onClick={() => {
                setSelectedGroupId("all");
                searchInputRef.current?.focus();
              }}
            >
              <Server className="size-3.5" />
              {t("Hosts")}
            </Button>
            <Button
              variant="ghost"
              className="h-7 w-full justify-start gap-2 whitespace-normal rounded px-2 text-left wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium text-xs"
              onClick={() =>
                document
                  .getElementById("session-stage")
                  ?.scrollIntoView({ behavior: "smooth" })
              }
            >
              <Terminal className="size-3.5" />
              {t("Sessions")}{" "}
              <span className="ml-auto hidden text-[11px] text-muted-foreground tabular-nums sm:inline">
                {activeSessionCount}
              </span>
            </Button>
            <Button
              variant="ghost"
              className="h-7 w-full justify-start gap-2 whitespace-normal rounded px-2 text-left wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium text-xs"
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
              <Folder className="size-3.5" />
              {t("Files")}{" "}
              <span className="ml-auto hidden text-[11px] text-muted-foreground tabular-nums sm:inline">
                {activeTransferCount}
              </span>
            </Button>
          </div>
          <div className="hidden md:contents">
            <span className="mt-3 mb-1 block px-2 text-[10px] font-semibold text-muted-foreground uppercase tracking-wider">
              {t("GROUPS")}
            </span>
            <Button
              variant="ghost"
              className="h-7 w-full justify-start gap-2 whitespace-normal rounded px-2 text-left wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium text-xs"
              aria-pressed={selectedGroupId === "all"}
              onClick={() => setSelectedGroupId("all")}
            >
              <FolderTree className="size-3.5" />
              {t("All hosts")}{" "}
              <span className="ml-auto hidden text-[11px] text-muted-foreground tabular-nums sm:inline">
                {hosts.length}
              </span>
            </Button>
            {groups.map((group) => (
              <Button
                key={group.id}
                variant="ghost"
                className="h-7 w-full justify-start gap-2 whitespace-normal rounded px-2 text-left wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium text-xs"
                aria-pressed={selectedGroupId === group.id}
                onClick={() => setSelectedGroupId(group.id)}
              >
                <Folder className="size-3.5" />
                {group.name}
              </Button>
            ))}
          </div>
          <div className="mt-2 grid grid-cols-2 gap-1 border-t border-border pt-2 md:mt-auto md:grid-cols-1">
            <Button
              variant="ghost"
              className="h-7 w-full justify-start gap-2 whitespace-normal rounded px-2 text-left wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium text-xs"
              onClick={() => setPanel("vault")}
            >
              <KeyRound className="size-3.5" />
              {t("Credentials")}
            </Button>
            <Button
              variant="ghost"
              className="h-7 w-full justify-start gap-2 whitespace-normal rounded px-2 text-left wrap-anywhere hover:bg-accent aria-pressed:bg-secondary aria-pressed:font-medium text-xs"
              onClick={() => setPanel("settings")}
            >
              <Settings className="size-3.5" />
              {t("Settings")}
            </Button>
          </div>
        </nav>
        <div className="min-w-0 space-y-3 bg-canvas p-2.5 sm:p-3">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border/50 pb-2">
            <div className="flex items-center gap-2">
              <h1 className="text-sm font-semibold">{t("Sessions")}</h1>
              <span className="hidden text-[11px] text-muted-foreground sm:inline">
                · {t("Local storage · macOS Keychain")}
              </span>
            </div>
            <div className="flex items-center gap-2">
              <div className="w-36 sm:w-44">
                <SelectField
                  hideLabel
                  aria-label={t("Active Workspace")}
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
                    <option value="">{t("No workspace")}</option>
                  ) : (
                    workspaces.map((ws) => (
                      <option key={ws.id} value={ws.id}>
                        {ws.name}
                      </option>
                    ))
                  )}
                </SelectField>
              </div>
            </div>
          </div>
          {!ipcReady && (
            <p className="text-pretty text-xs text-muted-foreground">
              {t(
                "Open the desktop app to manage saved hosts and connect. Browser preview has no native access.",
              )}
            </p>
          )}
          <div className="grid grid-cols-1 items-start gap-3 lg:grid-cols-[250px_minmax(0,1fr)]">
            <aside
              className="min-w-0 rounded-lg border border-border bg-card p-2.5"
              aria-label={t("Host inventory")}
              aria-busy={inventoryLoading}
            >
              <div className="mb-2 flex items-center justify-between gap-2">
                <h2 className="text-xs font-semibold">
                  {t("Hosts")}{" "}
                  <span className="text-xs font-normal text-muted-foreground">
                    {filteredHosts.length}
                  </span>
                </h2>
                <Button
                  variant="default"
                  size="sm"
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
                  <Plus className="size-3" />
                  {t("Add host")}
                </Button>
              </div>
              <div className="relative mb-2 [&_input]:pr-10">
                <Input
                  ref={searchInputRef}
                  type="search"
                  aria-label={t("Search hosts, addresses, usernames, or tags")}
                  placeholder={t("Search hosts…")}
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  onKeyDown={handleSearchKeyDown}
                />
                <span className="pointer-events-none absolute top-2 right-2 text-[10px] text-muted-foreground">
                  ⌘ K
                </span>
              </div>
              <div className="mb-2 md:hidden">
                <SelectField
                  aria-label={t("Host group filter")}
                  value={selectedGroupId}
                  onValueChange={setSelectedGroupId}
                >
                  <option value="all">{t("All hosts")}</option>
                  {groups.map((group) => (
                    <option key={group.id} value={group.id}>
                      {group.name}
                    </option>
                  ))}
                </SelectField>
              </div>

              {inventoryLoading ? (
                <div
                  className="py-4 text-xs text-muted-foreground"
                  role="status"
                >
                  <span>{t("Loading hosts…")}</span>
                  <div className="mt-2 h-10 rounded-md bg-muted motion-safe:animate-pulse" />
                  <div className="mt-2 h-10 rounded-md bg-muted motion-safe:animate-pulse" />
                  <div className="mt-2 h-10 rounded-md bg-muted motion-safe:animate-pulse" />
                </div>
              ) : filteredHosts.length === 0 ? (
                <p className="py-4 text-xs text-muted-foreground">
                  {searchQuery || selectedGroupId !== "all" ? (
                    <>
                      {t("No matching hosts.")}{" "}
                      <Button
                        variant="link"
                        size="xs"
                        onClick={() => {
                          setSearchQuery("");
                          setSelectedGroupId("all");
                        }}
                      >
                        {t("Clear filters")}
                      </Button>
                    </>
                  ) : (
                    t(
                      "No hosts in this workspace. Use Add host to get started.",
                    )
                  )}
                </p>
              ) : (
                <ul className="m-0 grid list-none gap-1 p-0 max-h-[calc(100vh-210px)] overflow-y-auto overscroll-contain">
                  {filteredHosts.map((host) => (
                    <li key={host.id}>
                      <Button
                        variant="ghost"
                        className="h-auto w-full items-start justify-start gap-2 whitespace-normal rounded px-2 py-1.5 text-left hover:bg-accent aria-current:bg-secondary aria-current:border-border border border-transparent [&>svg]:mt-0.5"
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
                          <Monitor className="size-3.5 shrink-0" />
                        ) : (
                          <Terminal className="size-3.5 shrink-0" />
                        )}
                        <span className="grid min-w-0 flex-1 gap-0.5">
                          <strong className="text-xs font-medium wrap-anywhere leading-snug">
                            {host.displayName}
                          </strong>
                          <span className="text-[11px] font-normal text-muted-foreground wrap-anywhere leading-tight">
                            {host.address} ·{" "}
                            {[
                              ...new Set(
                                host.profiles.map((profile) =>
                                  profile.protocol.toUpperCase(),
                                ),
                              ),
                            ].join(" / ") || t("No profile")}
                          </span>
                          <Badge className="mt-1 w-fit">
                            {t(host.environment)}
                          </Badge>
                        </span>
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
            </aside>
            <main
              className="flex min-w-0 flex-col gap-3"
              aria-label={t("Session Workspace")}
            >
              <div className="flex flex-wrap items-center justify-between gap-1.5 rounded-lg border border-border bg-card p-2">
                <div
                  className="flex min-w-0 flex-wrap items-center gap-1.5 text-xs text-muted-foreground"
                  role="tablist"
                  aria-label={t("Open Sessions")}
                >
                  {tabs.length === 0 ? (
                    <span className="px-1 text-xs">{t("No open session tabs")}</span>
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
                          className="h-7 max-w-full gap-1.5 rounded px-2 text-xs border border-border bg-background text-foreground hover:bg-accent aria-selected:bg-accent aria-selected:font-medium [&>span:first-child]:wrap-anywhere"
                          onClick={() => setActiveTabId(tab.id)}
                        >
                          <span>{title}</span>
                          <Badge>{t(tab.status)}</Badge>
                        </Button>
                      );
                    })
                  )}
                </div>
                <div className="flex flex-wrap items-center gap-1.5">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => void handleSaveLayoutSnapshot()}
                  >
                    {t("Save Layout")}
                  </Button>
                </div>
              </div>

              {activeBannerError && panel === null && (
                <div
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-destructive/10 px-3 py-2 text-xs text-destructive wrap-anywhere"
                  role="alert"
                >
                  <span>
                    <strong>[{activeBannerError.code}]</strong>{" "}
                    {t(activeBannerError.message)}
                  </span>
                  <Button
                    type="button"
                    variant="outline"
                    size="xs"
                    onClick={() => setActiveBannerError(null)}
                  >
                    {t("Dismiss")}
                  </Button>
                </div>
              )}

              {activeTabContext?.host.environment === "production" && (
                <div
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-production px-3 py-2 text-xs text-production-foreground wrap-anywhere"
                  role="status"
                >
                  <span>
                    {t("PRODUCTION ENVIRONMENT WARNING — Connected target")}{" "}
                    {activeTabContext.host.displayName} (
                    {activeTabContext.host.address}
                    {t(
                      ") is marked PRODUCTION. Verify all commands and file mutations.",
                    )}
                  </span>
                  <Badge variant="destructive">{t("PRODUCTION")}</Badge>
                </div>
              )}

              {activeTab?.sessionId &&
                activeTab.status === "connected" &&
                activeTabContext?.profile.protocol === "ssh" && (
                  <section className="grid gap-2 rounded-lg border border-border bg-card p-2.5 text-xs sm:p-3" aria-label={t("Local SSH tunnels")}>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <strong>{t("Local SSH tunnels")}</strong>
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        onClick={() => setTunnelFormOpen((open) => !open)}
                      >
                        {t(tunnelFormOpen ? "Cancel" : "New tunnel")}
                      </Button>
                    </div>
                    {(tunnelsBySession[activeTab.sessionId] ?? []).length === 0 ? (
                      <p className="text-muted-foreground">{t("No active tunnels")}</p>
                    ) : (
                      <ul className="grid gap-1.5">
                        {(tunnelsBySession[activeTab.sessionId] ?? []).map((tunnel) => (
                          <li key={tunnel.id} className="flex flex-wrap items-center gap-2">
                            <code className="wrap-anywhere">
                              {tunnel.localAddress}:{tunnel.localPort} → {tunnel.remoteHost}:{tunnel.remotePort}
                            </code>
                            <Badge>{t(tunnel.status)}</Badge>
                            <Button
                              type="button"
                              variant="ghost"
                              size="xs"
                              className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                              aria-label={`${t("Stop tunnel on local port")} ${tunnel.localPort}`}
                              onClick={() => void handleStopTunnel(activeTab.sessionId!, tunnel.id)}
                            >
                              {t("Stop")}
                            </Button>
                          </li>
                        ))}
                      </ul>
                    )}
                    {tunnelFormOpen && (
                      <form
                        className="grid gap-2 border-t border-border pt-2 sm:grid-cols-[minmax(6rem,0.6fr)_minmax(10rem,1.4fr)_minmax(6rem,0.6fr)_auto]"
                        onSubmit={(event) => {
                          event.preventDefault();
                          void handleStartTunnel();
                        }}
                      >
                        <Input
                          type="number"
                          min={1}
                          max={65535}
                          step={1}
                          required
                          aria-label={t("Local port")}
                          placeholder={t("Local port")}
                          value={tunnelForm.localPort}
                          onChange={(event) =>
                            setTunnelForm((form) => ({ ...form, localPort: event.target.value }))
                          }
                        />
                        <Input
                          type="text"
                          required
                          aria-label={t("Remote destination host")}
                          placeholder={t("Remote destination host")}
                          value={tunnelForm.remoteHost}
                          onChange={(event) =>
                            setTunnelForm((form) => ({ ...form, remoteHost: event.target.value }))
                          }
                        />
                        <Input
                          type="number"
                          min={1}
                          max={65535}
                          step={1}
                          required
                          aria-label={t("Remote port")}
                          placeholder={t("Remote port")}
                          value={tunnelForm.remotePort}
                          onChange={(event) =>
                            setTunnelForm((form) => ({ ...form, remotePort: event.target.value }))
                          }
                        />
                        <Button type="submit" size="sm" disabled={tunnelStarting}>
                          {t(tunnelStarting ? "Starting…" : "Start tunnel")}
                        </Button>
                      </form>
                    )}
                  </section>
                )}

              <div className="min-w-0" id="session-stage">
                {!activeTab ? (
                  <div className="min-h-64 rounded-lg border border-border bg-terminal p-4 text-xs text-terminal-foreground [&_h2]:text-sm [&_p]:mt-1.5 [&_p]:max-w-[65ch] [&_div]:mt-3">
                    <p>
                      {t(
                        "Select an SSH profile to open a terminal or browse files.",
                      )}
                    </p>
                  </div>
                ) : activeTab.status === "restored_disconnected" ? (
                  <div className="min-h-64 rounded-lg border border-border bg-terminal p-4 text-xs text-terminal-foreground [&_h2]:text-sm [&_p]:mt-1.5 [&_p]:max-w-[65ch] [&_div]:mt-3">
                    <h2>{t("Restored tab placeholder — not connected")}</h2>
                    <p>
                      {t(
                        "Saved workspace tabs never auto-connect on startup (FR-012 / TC-011). Click below to initiate a verified connection.",
                      )}
                    </p>
                    <div className="flex flex-wrap items-center gap-2">
                      <Button
                        type="button"
                        variant="default"
                        size="sm"
                        onClick={() =>
                          void handleOpenSessionTab(
                            activeTab.profileId,
                            activeTab.kind,
                            activeTab.id,
                          )
                        }
                      >
                        {t("Connect Now")}
                      </Button>
                    </div>
                  </div>
                ) : activeTab.kind === "terminal" ? (
                  <div className="flex min-w-0 flex-col overflow-hidden rounded-lg border border-border bg-card">
                    <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-1.5 text-xs">
                      <div className="flex items-center gap-1.5">
                        <strong>
                          {activeTabContext?.host.displayName ??
                            t("SSH Session")}
                        </strong>{" "}
                        {t("• Status:")} <Badge>{t(activeTab.status)}</Badge> •
                        PTY: {activeTab.columns}x{activeTab.rows}
                      </div>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Button
                          type="button"
                          variant="outline"
                          size="xs"
                          onClick={() => void handleResizePty(120, 36)}
                        >
                          {t("Resize 120x36")}
                        </Button>
                        <Button
                          type="button"
                          variant="outline"
                          size="xs"
                          onClick={() =>
                            void handleOpenSessionTab(
                              activeTab.profileId,
                              "terminal",
                              activeTab.id,
                            )
                          }
                        >
                          {t("Reconnect")}
                        </Button>
                        {activeTab.sessionId && (
                          <Button
                            type="button"
                            variant="ghost"
                            size="xs"
                            className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                            onClick={() =>
                              void handleDisconnectSession(activeTab.sessionId!)
                            }
                          >
                            {t("Disconnect")}
                          </Button>
                        )}
                      </div>
                    </div>

                    <TerminalOutput
                      key={activeTab.sessionId}
                      label={t("SSH Terminal Output")}
                      columns={activeTab.columns}
                      rows={activeTab.rows}
                      output={(activeTab.sessionId && terminalBuffers[activeTab.sessionId]) || ""}
                    />

                    <div className="flex flex-wrap items-center gap-2 border-t border-border p-2 [&_input]:h-7.5 [&_input]:text-xs [&_input]:min-w-36 [&_input]:flex-1">
                      <Input
                        type="text"
                        aria-label={t("SSH Terminal Command Input")}
                        placeholder={t("Shell input…")}
                        value={terminalCommandInput}
                        onChange={(e) =>
                          setTerminalCommandInput(e.target.value)
                        }
                        onKeyDown={handleTerminalInputKeyDown}
                      />
                      <Button
                        type="button"
                        variant="default"
                        size="sm"
                        onClick={() => void handleSendTerminalCommand()}
                      >
                        {t("Send")}
                      </Button>
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        onClick={() => void handleSendTerminalCommand([3])}
                      >
                        {t("Send Ctrl+C")}
                      </Button>
                    </div>
                  </div>
                ) : (
                  <div className="flex min-w-0 flex-col gap-2.5 rounded-lg border border-border bg-card p-2.5 sm:p-3">
                    <div className="grid min-w-0 gap-2 [&>div]:min-w-0">
                      <Input
                        type="text"
                        className="min-w-0 h-7.5 text-xs"
                        aria-label={t("Remote SFTP Directory Path")}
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
                      <div className="flex flex-wrap items-center gap-2">
                        {activeTab.sessionId && (
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            onClick={() =>
                              void handleRefreshSftp(
                                activeTab.sessionId!,
                                activeTab.remotePath,
                              )
                            }
                          >
                            {t("List Directory")}
                          </Button>
                        )}
                        <Input
                          type="text"
                          aria-label={t("New Remote Folder Name")}
                          placeholder={t("New folder...")}
                          value={newFolderName}
                          className="h-7.5 text-xs max-w-44"
                          onChange={(e) => setNewFolderName(e.target.value)}
                        />
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={() => void handleCreateRemoteDirectory()}
                        >
                          {t("New Folder")}
                        </Button>
                        <SelectField
                          aria-label={t("Transfer Conflict Policy")}
                          value={sftpConflictPolicy}
                          onValueChange={(value) =>
                            setSftpConflictPolicy(
                              value as "rename" | "skip" | "overwrite",
                            )
                          }
                        >
                          <option value="rename">
                            {t("Conflict: Auto-Rename")}
                          </option>
                          <option value="skip">
                            {t("Conflict: Skip Existing")}
                          </option>
                          <option value="overwrite">
                            {t("Conflict: Overwrite (Confirm)")}
                          </option>
                        </SelectField>
                        <Button
                          type="button"
                          variant="default"
                          size="sm"
                          onClick={() => void handleUploadFile()}
                        >
                          {t("Upload File")}
                        </Button>
                      </div>
                    </div>

                    <Table
                      className="min-w-[640px]"
                      aria-label={t("Remote SFTP Files")}
                    >
                      <TableHeader>
                        <TableRow>
                          <TableHead>{t("Name")}</TableHead>
                          <TableHead>{t("Kind")}</TableHead>
                          <TableHead>{t("Size")}</TableHead>
                          <TableHead>{t("Permissions")}</TableHead>
                          <TableHead>{t("Modified")}</TableHead>
                          <TableHead>{t("Actions")}</TableHead>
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
                              {t(
                                "No files listed. Use List Directory to refresh.",
                              )}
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
                                  {t("SYMLINK (NO RECURSE)")}
                                </Badge>
                              ) : (
                                t(entry.kind)
                              )}
                            </TableCell>
                            <TableCell>
                              {entry.size !== null ? `${entry.size} B` : "—"}
                            </TableCell>
                            <TableCell>{entry.permissions ?? "—"}</TableCell>
                            <TableCell>{entry.modifiedAt ?? "—"}</TableCell>
                            <TableCell>
                              <div className="flex flex-wrap items-center gap-1.5">
                                {entry.kind === "file" && (
                                  <Button
                                    type="button"
                                    variant="outline"
                                    size="xs"
                                    onClick={() =>
                                      void handleDownloadFile(entry.path)
                                    }
                                  >
                                    {t("Download")}
                                  </Button>
                                )}
                                {activeTab.sessionId && (
                                  <Button
                                    type="button"
                                    variant="ghost"
                                    size="xs"
                                    className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                                    onClick={() =>
                                      void requestDestructiveConfirmation(
                                        {
                                          action: "sftp.delete",
                                          sessionId: activeTab.sessionId!,
                                          path: entry.path,
                                        },
                                        `${t("Delete remote entry")} ${entry.path}`,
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
                                    {t("Delete")}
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
                className="rounded-lg border border-border bg-card p-2.5 sm:p-3"
                aria-label={t("Transfers")}
              >
                <h2 className="text-xs font-semibold mb-1.5">
                  {t("Transfers")}{" "}
                  <span className="text-xs font-normal text-muted-foreground">
                    {transfers.length}
                  </span>
                </h2>
                {transfers.length > 0 && (
                  <Table
                    className="min-w-[560px]"
                    aria-label={t("SFTP Transfer Queue")}
                  >
                    <TableHeader>
                      <TableRow>
                        <TableHead>{t("Direction")}</TableHead>
                        <TableHead>{t("Remote Path")}</TableHead>
                        <TableHead>{t("Status")}</TableHead>
                        <TableHead>{t("Progress")}</TableHead>
                        <TableHead>{t("Action")}</TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {transfers.map((job) => (
                        <TableRow key={job.id}>
                          <TableCell>
                            {t(job.direction.toUpperCase())}
                          </TableCell>
                          <TableCell>{job.remotePath}</TableCell>
                          <TableCell>
                            <Badge>{t(job.status)}</Badge>
                            {job.errorCode ? ` (${job.errorCode})` : ""}
                          </TableCell>
                          <TableCell>
                            {job.bytesTransferred} /{" "}
                            {job.bytesTotal ?? t("unknown")} B
                          </TableCell>
                          <TableCell>
                            {(job.status === "running" ||
                              job.status === "validating" ||
                              job.status === "created") && (
                              <Button
                                type="button"
                                variant="ghost"
                                size="xs"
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
                                {t("Cancel")}
                              </Button>
                            )}
                          </TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                )}
                {transfers.length === 0 && (
                  <p className="py-3 text-xs text-muted-foreground">
                    {t("No active transfers.")}
                  </p>
                )}
              </section>
              {selectedHost && (
                <section
                  className="min-w-0 rounded-lg border border-border bg-card p-2.5 sm:p-3 [&>[data-slot=select-trigger]]:mt-2"
                  aria-label={t("Selected host profile")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2 [&_h2]:wrap-anywhere">
                    <div>
                      <h2 className="text-xs font-semibold">{selectedHost.displayName}</h2>
                    </div>
                    {selectedHost.environment === "production" && (
                      <Badge variant="destructive">{t("PRODUCTION")}</Badge>
                    )}
                  </div>
                  {selectedHost.profiles.length > 1 && (
                    <SelectField
                      hideLabel
                      aria-label={t("Connection profile")}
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
                  <dl className="my-2.5 grid grid-cols-2 gap-2 text-xs sm:grid-cols-3 [&_dt]:text-[11px] [&_dt]:text-muted-foreground [&_dd]:mt-0.5 [&_dd]:text-xs [&_dd]:font-medium [&_dd]:min-w-0 [&_dd]:select-text [&_dd]:wrap-anywhere">
                    {selectedProfile && (
                      <>
                        <div>
                          <dt>{t("Profile")}</dt>
                          <dd>
                            {selectedProfile.protocol.toUpperCase()} ·{" "}
                            {selectedProfile.port}
                          </dd>
                        </div>
                        <div>
                          <dt>{t("Username")}</dt>
                          <dd>{selectedProfile.username}</dd>
                        </div>
                        <div>
                          <dt>{t("Authentication")}</dt>
                          <dd>
                            {t(selectedProfile.authMethod.replace(/_/g, " "))}
                          </dd>
                        </div>
                      </>
                    )}
                  </dl>
                  {selectedProfile?.protocol === "rdp" ? (
                    <>
                      <p className="mb-2.5 rounded-md bg-warning px-2.5 py-1.5 text-xs text-warning-foreground">
                        {t(
                          "Sign in inside Windows App. This app cannot track the external connection.",
                        )}
                      </p>
                      <Button
                        className="w-full"
                        size="sm"
                        disabled={
                          rdpLaunch[selectedProfile.id] === "launching" ||
                          !ipcReady
                        }
                        onClick={() => void handleLaunchRdp(selectedProfile.id)}
                      >
                        <ExternalLink className="size-3.5" />
                        {rdpLaunch[selectedProfile.id] === "launching"
                          ? t("Opening Windows App…")
                          : t("Open in Windows App")}
                      </Button>
                      <p
                        className="mt-1.5 mb-2 text-xs text-muted-foreground"
                        role="status"
                      >
                        {rdpLaunch[selectedProfile.id] === "launched"
                          ? t(
                              "Windows App launched · connection status unavailable",
                            )
                          : rdpLaunch[selectedProfile.id] === "failed"
                            ? t(
                                "Launch failed. Copy the endpoint or check Settings.",
                              )
                            : rdpClient === false
                              ? t(
                                  "Windows App not found. Install it in Applications, or copy the endpoint.",
                                )
                              : t("External RDP client")}
                      </p>
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() =>
                          void handleCopyEndpoint(
                            `${selectedHost.address.includes(":") ? `[${selectedHost.address}]` : selectedHost.address}:${selectedProfile.port}`,
                          )
                        }
                      >
                        <Copy className="size-3.5" />
                        {copiedEndpoint ===
                        `${selectedHost.address.includes(":") ? `[${selectedHost.address}]` : selectedHost.address}:${selectedProfile.port}`
                          ? t("Copied")
                          : t("Copy endpoint")}
                      </Button>
                    </>
                  ) : selectedProfile ? (
                    <div className="flex flex-wrap items-center gap-2">
                      <Button
                        disabled={!ipcReady}
                        size="sm"
                        onClick={() =>
                          void handleOpenSessionTab(
                            selectedProfile.id,
                            "terminal",
                          )
                        }
                      >
                        <Terminal className="size-3.5" />
                        {t("Connect SSH")}
                      </Button>
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={!ipcReady}
                        onClick={() =>
                          void handleOpenSessionTab(selectedProfile.id, "sftp")
                        }
                      >
                        <Folder className="size-3.5" />
                        {t("Open SFTP")}
                      </Button>
                    </div>
                  ) : (
                    <p className="text-xs text-muted-foreground">
                      {t(
                        "No connection profile. Edit this host to attach SSH or Windows RDP.",
                      )}
                    </p>
                  )}
                  <div className="mt-3 flex flex-wrap items-center gap-2 border-t border-border/50 pt-2.5">
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => handleEditHost(selectedHost)}
                    >
                      {t("Edit host / profiles")}
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                      onClick={() =>
                        void requestDestructiveConfirmation(
                          { action: "host.delete", hostId: selectedHost.id },
                          `${t("Delete host")} ${selectedHost.displayName} (${selectedHost.address})`,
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
                      {t("Delete host")}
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
            <div className="grid min-w-0 gap-2.5">
              <DialogTitle id="trust-dialog-title">
                {t("Verify Unknown SSH Host Key Fingerprint")}
              </DialogTitle>
              <p id="trust-description" className="text-xs text-muted-foreground">
                {t(
                  "Authentication is blocked until you verify the SSH host key for",
                )}{" "}
                <strong className="text-foreground">
                  {trustChallenge.endpoint}:{trustChallenge.port}
                </strong>
                .
              </p>
              <div className="rounded-md bg-secondary p-2.5 font-mono text-xs leading-relaxed wrap-anywhere">
                <div>
                  {t("Algorithm:")} {trustChallenge.keyAlgorithm}
                </div>
                <div>
                  {t("Fingerprint:")} {trustChallenge.fingerprintSha256}
                </div>
                <div>
                  {t("Expires:")} {trustChallenge.expiresAt}
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                  autoFocus
                  onClick={() => void handleTrustDecision("reject")}
                >
                  {t("Reject Connection")}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => void handleTrustDecision("trust_once")}
                >
                  {t("Trust Once (Session Only)")}
                </Button>
                <Button
                  type="button"
                  variant="default"
                  size="sm"
                  onClick={() => void handleTrustDecision("trust_and_save")}
                >
                  {t("Trust & Pin Host Key")}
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
            <div className="grid min-w-0 gap-2.5">
              <DialogTitle id="confirm-dialog-title">
                {t("Confirm Destructive Operation")}
              </DialogTitle>
              <p id="confirm-description" className="text-xs text-muted-foreground">{pendingConfirmation.description}</p>
              <div className="rounded-md bg-secondary p-2.5 font-mono text-xs leading-relaxed wrap-anywhere">
                <div>
                  {t("Action:")} {pendingConfirmation.challenge.action}
                </div>
                <div>
                  {t("Summary:")} {pendingConfirmation.challenge.summary}
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  autoFocus
                  onClick={() => setPendingConfirmation(null)}
                >
                  {t("Cancel")}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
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
                  {t("Confirm Action")}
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
        <DialogContent className="max-h-[88dvh] overflow-y-auto sm:max-w-md">
          <DialogHeader>
            <DialogTitle>
              {panel === "host"
                ? t("Host & connection profiles")
                : panel === "vault"
                  ? t("Credentials")
                  : t("Settings")}
            </DialogTitle>
            <DialogDescription>
              {panel === "host"
                ? t("Save a host, then attach its connection profile.")
                : panel === "vault"
                  ? t(
                      "Secrets stay in macOS Keychain. Profiles store only references.",
                    )
                  : t("Local workspaces and external RDP client.")}
            </DialogDescription>
          </DialogHeader>
          {activeBannerError && (
            <div
              className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-destructive/10 px-3 py-2 text-xs text-destructive wrap-anywhere"
              role="alert"
            >
              <span>{t(activeBannerError.message)}</span>
              <Button
                variant="outline"
                size="xs"
                onClick={() => setActiveBannerError(null)}
              >
                {t("Dismiss")}
              </Button>
            </div>
          )}
          {panel === "host" && (
            <>
              {" "}
              <section className="min-w-0" aria-labelledby="host-form-heading">
                <div className="mb-2">
                  <h3 id="host-form-heading" className="text-xs font-semibold">
                    {hostForm.id ? t("Edit host") : t("Create host")}
                  </h3>
                </div>
                <div className="grid gap-2.5">
                  <label className="grid gap-1 [&>span]:text-xs [&>span]:font-medium">
                    <span>{t("Host Display Name")}</span>
                    <Input
                      type="text"
                      aria-label={t("Host Display Name")}
                      placeholder={t("Display name (e.g. Prod Bastion)")}
                      value={hostForm.displayName}
                      onChange={(e) =>
                        setHostForm((prev) => ({
                          ...prev,
                          displayName: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <label className="grid gap-1 [&>span]:text-xs [&>span]:font-medium">
                    <span>{t("Host Address")}</span>
                    <Input
                      type="text"
                      aria-label={t("Host Address")}
                      placeholder={t("Hostname or IP (e.g. 10.0.1.15)")}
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
                    aria-label={t("Host group")}
                    value={hostForm.groupId}
                    onValueChange={(value) =>
                      setHostForm((prev) => ({ ...prev, groupId: value }))
                    }
                  >
                    <option value="">{t("No group")}</option>
                    {groups.map((group) => (
                      <option key={group.id} value={group.id}>
                        {group.name}
                      </option>
                    ))}
                  </SelectField>
                  <SelectField
                    aria-label={t("Host Environment")}
                    value={hostForm.environment}
                    onValueChange={(value) =>
                      setHostForm((prev) => ({
                        ...prev,
                        environment: value as Environment,
                      }))
                    }
                  >
                    <option value="development">{t("Development")}</option>
                    <option value="staging">{t("Staging")}</option>
                    <option value="production">
                      {t("Production (High Risk)")}
                    </option>
                  </SelectField>
                  <label className="grid gap-1 [&>span]:text-xs [&>span]:font-medium">
                    <span>{t("Host Tag")}</span>
                    <Input
                      type="text"
                      aria-label={t("Host Tag")}
                      placeholder={t("Optional tag (e.g. bastion)")}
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
                    size="sm"
                    disabled={
                      !ipcReady ||
                      !hostForm.displayName.trim() ||
                      !hostForm.address.trim()
                    }
                    onClick={() => void handleSaveHost()}
                  >
                    {hostForm.id ? t("Save Host Update") : t("Save Host")}
                  </Button>
                </div>

                <hr className="my-2.5 border-border" />

                <div className="grid gap-2.5">
                  <SelectField
                    aria-label={t("Profile Target Host")}
                    value={profileForm.hostId}
                    onValueChange={(value) =>
                      setProfileForm((prev) => ({ ...prev, hostId: value }))
                    }
                  >
                    <option value="">{t("Select target host...")}</option>
                    {hosts.map((h) => (
                      <option key={h.id} value={h.id}>
                        {h.displayName} ({h.address})
                      </option>
                    ))}
                  </SelectField>
                  <SelectField
                    aria-label={t("Profile protocol")}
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
                  <label className="grid gap-1 [&>span]:text-xs [&>span]:font-medium">
                    <span>{t("Profile Username")}</span>
                    <Input
                      type="text"
                      aria-label={t("Profile Username")}
                      placeholder={t("Username")}
                      value={profileForm.username}
                      onChange={(e) =>
                        setProfileForm((prev) => ({
                          ...prev,
                          username: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <label className="grid gap-1 [&>span]:text-xs [&>span]:font-medium">
                    <span>{t("Profile Port")}</span>
                    <Input
                      type="number"
                      aria-label={t("Profile Port")}
                      placeholder={t("Port (1-65535)")}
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
                        aria-label={t("SSH Auth Method")}
                        value={profileForm.authMethod}
                        onValueChange={(value) =>
                          setProfileForm((prev) => ({
                            ...prev,
                            authMethod: value as AuthMethod,
                            credentialRefId: "",
                          }))
                        }
                      >
                        <option value="password">
                          {t("Password (Keychain Ref)")}
                        </option>
                        <option value="private_key">
                          {t("Private Key File")}
                        </option>
                        <option value="ssh_agent">macOS SSH Agent</option>
                      </SelectField>

                      {profileForm.authMethod !== "ssh_agent" && (
                        <SelectField
                          aria-label={t("Keychain Credential Reference")}
                          value={profileForm.credentialRefId}
                          onValueChange={(value) =>
                            setProfileForm((prev) => ({
                              ...prev,
                              credentialRefId: value,
                            }))
                          }
                        >
                          <option value="">
                            {t("No Keychain reference selected")}
                          </option>
                          {credentials
                            .filter((cred) => cred.kind === (
                              profileForm.authMethod === "password"
                                ? "password" : "key_passphrase"
                            ))
                            .map((cred) => (
                              <option key={cred.id} value={cred.id}>
                                {cred.label} ({t(cred.kind)})
                              </option>
                            ))}
                        </SelectField>
                      )}

                      {profileForm.authMethod !== "ssh_agent" && (
                        <InlineCredential
                          key={`${profileForm.hostId}:${profileForm.authMethod}:${profileForm.username}`}
                          kind={profileForm.authMethod === "password"
                            ? "password" : "key_passphrase"}
                          label={`${profileForm.username.trim()}@${hosts.find((host) => host.id === profileForm.hostId)?.address ?? "SSH"}`}
                          disabled={
                            !ipcReady || !profileForm.hostId || !profileForm.username.trim()
                          }
                          onStored={(credential) => {
                            setCredentials((prev) => {
                              if (prev.some((c) => c.id === credential.id)) {
                                return prev.map((c) => (c.id === credential.id ? credential : c));
                              }
                              return [...prev, credential];
                            });
                            setProfileForm((prev) =>
                              prev.hostId === profileForm.hostId &&
                              prev.authMethod === profileForm.authMethod &&
                              prev.username === profileForm.username
                                ? { ...prev, credentialRefId: credential.id }
                                : prev,
                            );
                          }}
                          onError={setActiveBannerError}
                        />
                      )}

                      {profileForm.authMethod === "private_key" && (
                        <div className="flex flex-wrap items-center gap-2 text-xs">
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            onClick={() => void handlePickPrivateKey()}
                          >
                            {t("Pick Key File")}
                          </Button>
                          <span className="text-muted-foreground">
                            {profileForm.privateKeyGrant
                              ? profileForm.privateKeyGrant.displayName
                              : t("No key file selected")}
                          </span>
                        </div>
                      )}
                    </>
                  )}
                  {profileForm.protocol === "rdp" && (
                    <p className="text-xs text-muted-foreground">
                      {t(
                        "Windows App handles sign-in. Passwords and keys are never handed to the RDP client.",
                      )}
                    </p>
                  )}
                  <Button
                    type="button"
                    variant="default"
                    size="sm"
                    disabled={
                      !ipcReady ||
                      !profileForm.hostId ||
                      !profileForm.username.trim()
                    }
                    onClick={() => void handleSaveProfile()}
                  >
                    {profileForm.protocol === "rdp"
                      ? t("Attach RDP profile")
                      : t("Attach SSH profile")}
                  </Button>
                </div>
                <div className="mt-2.5 space-y-1.5">
                  {hosts
                    .find((host) => host.id === profileForm.hostId)
                    ?.profiles.map((profile) => (
                      <div
                        className="flex flex-wrap items-center justify-between gap-2 border-b border-border py-1.5 text-xs wrap-anywhere [&>span]:min-w-0"
                        key={profile.id}
                      >
                        <span>
                          {profile.protocol.toUpperCase()} · {profile.username}:
                          {profile.port}
                        </span>
                        <Button
                          variant="ghost"
                          size="xs"
                          className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                          onClick={() =>
                            void requestDestructiveConfirmation(
                              {
                                action: "profile.delete",
                                profileId: profile.id,
                              },
                              `${t("Delete")} ${profile.protocol.toUpperCase()} ${t("profile")} ${profile.username}:${profile.port}`,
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
                          {t("Remove")}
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
                <div className="mb-2">
                  <h3 id="vault-heading" className="text-xs font-semibold">
                    {t("macOS Keychain Vault (")}
                    {credentials.length})
                  </h3>
                </div>
                <ul className="mb-3 list-none p-0">
                  {credentials.map((cred) => (
                    <li
                      key={cred.id}
                      className="flex flex-wrap items-center justify-between gap-2 border-b border-border py-1.5 text-xs wrap-anywhere [&>span]:min-w-0"
                    >
                      <span>
                        <strong>{cred.label}</strong> ({t(cred.kind)}{" "}
                        {t("• opaque ref)")}
                      </span>
                      <Button
                        type="button"
                        variant="ghost"
                        size="xs"
                        className="bg-destructive/10 text-destructive hover:bg-destructive/15"
                        onClick={() =>
                          void requestDestructiveConfirmation(
                            {
                              action: "credentials.remove",
                              credentialRefId: cred.id,
                            },
                            `${t("Delete Keychain secret")} "${cred.label}"`,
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
                        {t("Remove")}
                      </Button>
                    </li>
                  ))}
                </ul>
                <div className="mt-2 grid gap-2.5">
                  <SelectField
                    aria-label={t("Credential Secret Kind")}
                    value={vaultForm.kind}
                    onValueChange={(value) =>
                      setVaultForm((prev) => ({
                        ...prev,
                        kind: value as CredentialKind,
                      }))
                    }
                  >
                    <option value="password">{t("SSH Password")}</option>
                    <option value="key_passphrase">
                      {t("Private Key Passphrase")}
                    </option>
                  </SelectField>
                  <label className="grid gap-1 [&>span]:text-xs [&>span]:font-medium">
                    <span>{t("Credential Label")}</span>
                    <Input
                      type="text"
                      aria-label={t("Credential Label")}
                      placeholder={t("Keychain label (e.g. Ops Bastion Pass)")}
                      value={vaultForm.label}
                      onChange={(e) =>
                        setVaultForm((prev) => ({
                          ...prev,
                          label: e.target.value,
                        }))
                      }
                    />
                  </label>
                  <label className="grid gap-1 [&>span]:text-xs [&>span]:font-medium">
                    <span>{t("Secret value")}</span>
                    <Input
                      type="password"
                      autoComplete="new-password"
                      aria-label={t("Secret Value")}
                      placeholder={t(
                        "Secret value (stored only in macOS Keychain)",
                      )}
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
                    size="sm"
                    onClick={() => void handleStoreCredential()}
                  >
                    {t("Store in Keychain")}
                  </Button>
                </div>
              </section>
            </>
          )}
          {panel === "settings" && (
            <>
              <SelectField
                aria-label={t("Language")}
                value={language}
                onValueChange={(value) =>
                  setLanguage(value === "vi" ? "vi" : "en")
                }
              >
                <option value="en">English</option>
                <option value="vi">Tiếng Việt</option>
              </SelectField>
              <div className="grid gap-2 py-2.5 text-xs [&_label]:font-medium">
                <h3 className="text-xs font-semibold">Windows RDP</h3>
                <p>
                  {rdpClient === null
                    ? t("Client detection runs in the desktop app.")
                    : rdpClient
                      ? t("Windows App is available.")
                      : t(
                          "Windows App not found. Install it in /Applications or ~/Applications.",
                        )}
                </p>
                <p className="text-muted-foreground">
                  {t(
                    "Open Windows App to sign in. An external session is reported as launched, never connected. If launch fails, copy the endpoint from the selected profile.",
                  )}
                </p>
              </div>
              <div className="grid gap-2 py-2.5 text-xs [&_label]:font-medium">
                <h3 className="text-xs font-semibold">{t("Workspaces")}</h3>
                <label htmlFor="new-workspace">{t("New workspace")}</label>
                <Input
                  id="new-workspace"
                  aria-label={t("New Workspace Name")}
                  value={newWorkspaceName}
                  onChange={(e) => setNewWorkspaceName(e.target.value)}
                />
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => void handleCreateWorkspace()}
                >
                  {t("Add workspace")}
                </Button>
              </div>
              <div className="grid gap-2 py-2.5 text-xs [&_label]:font-medium">
                <h3 className="text-xs font-semibold">{t("Host groups")}</h3>
                <label htmlFor="new-group">{t("New group")}</label>
                <Input
                  id="new-group"
                  aria-label={t("New Host Group Name")}
                  value={newGroupName}
                  onChange={(e) => setNewGroupName(e.target.value)}
                />
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => void handleCreateGroup()}
                >
                  {t("Add group")}
                </Button>
              </div>
            </>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}

export default function App(props: Parameters<typeof WorkspaceApp>[0]) {
  return (
    <LanguageProvider>
      <WorkspaceApp {...props} />
    </LanguageProvider>
  );
}
