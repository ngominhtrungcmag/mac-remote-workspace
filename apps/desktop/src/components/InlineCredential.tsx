import { useRef, useState } from "react";
import { useLanguage } from "../Language";
import {
  invokeIpc,
  normalizeAppError,
  type AppError,
  type CredentialKind,
  type CredentialReference,
} from "../shared/ipc/client";
import { Button } from "./ui/button";
import { Input } from "./ui/input";

export function InlineCredential({
  kind,
  label,
  disabled,
  onStored,
  onError,
}: {
  kind: CredentialKind;
  label: string;
  disabled?: boolean;
  onStored: (credential: CredentialReference) => void;
  onError: (error: AppError) => void;
}) {
  const { t } = useLanguage();
  const input = useRef<HTMLInputElement>(null);
  const saving = useRef(false);
  const [pending, setPending] = useState(false);

  async function save() {
    if (disabled || saving.current || !input.current?.reportValidity()) return;
    saving.current = true;
    setPending(true);
    try {
      // Clear the input immediately; only the IPC request retains the secret while saving.
      const request = { kind, label, value: input.current.value };
      input.current.value = "";
      onStored(await invokeIpc("credentials.store", request));
    } catch (error) {
      onError(normalizeAppError(error));
    } finally {
      saving.current = false;
      setPending(false);
    }
  }

  const title = kind === "password" ? "New SSH password" : "New key passphrase";
  return (
    <div className="grid gap-1.5">
      <label className="grid gap-1 text-xs font-medium">
        <span>{t(title)}</span>
        <Input
          ref={input}
          type="password"
          autoComplete="new-password"
          required
          disabled={disabled || pending}
        />
      </label>
      <p className="text-xs text-muted-foreground">
        {t("Saved locally in macOS Keychain. The saved credential is selected automatically.")}
      </p>
      <Button
        type="button"
        variant="outline"
        disabled={disabled || pending}
        onClick={() => void save()}
      >
        {t(pending ? "Saving to Keychain…" : "Save to Keychain")}
      </Button>
    </div>
  );
}
