# Project documents

The Rust/GPUI implementation in the repository root is the only active product target. The former Swift implementation was removed during the 2026-12-19 cutover. Older ADRs and design extracts preserve product intent and historical provenance, not current framework guidance.

`docs/implementation/IMPLEMENTATION_PLAYBOOK.md` and its active task define the current delivery plan. `docs/08-ipc-contracts.md` is retained as a logical service-contract reference; there is no Tauri IPC layer in the native app.

The D01–D16 working documents below preserve the original requirement IDs and product intent, with implementation choices reconciled to ADR-010. The original Markdown, Word, and PDF files are preserved in [`reference/`](reference/) as historical source. Mermaid diagrams remain embedded in their source sections.

## Start here for users

- [First connection](user-first-connection.md)
- [Migration and comparison](user-migration.md)
- [Current source-build details](user-source-preview.md)
- [Platform support and install/uninstall contract](implementation/PLATFORM-SUPPORT.md)
- [Launch evidence checklist](adoption-release-checklist.md)

## Product and requirements

- [D01 — Product requirements](01-vision-prd.md)
- [D02 — Software requirements](02-srs.md)
- [D03 — User journeys and states](03-user-journeys.md)
- [D04 — UX/UI](04-ux-ui.md)
- [Native control and status review](design/native-controls.md)
- [Terminal Atlas visual design boards](design/terminal-atlas/README.md)

## Architecture and security

- [D05 — Architecture](05-architecture.md)
- [D06 — Data model](06-data-model.md)
- [D07 — Protocols and sessions](07-protocols-sessions.md)
- [D08 — Native AppCore service contracts](08-ipc-contracts.md)
- [D09 — Security](09-security.md)

## Delivery and operations

- [D10 — Test plan](10-test-plan.md)
- [D11 — Build, release, and runbook](11-build-release-runbook.md)
- [D12 — Roadmap and backlog](12-roadmap-backlog.md)
- [D13 — ADRs, risks, and spikes](13-adr-risks.md)
- [D14 — Governance](14-governance.md)
- [D15 — Research references](15-research-references.md)
- [D16 — Implementation blueprint](16-implementation-blueprint.md)

## Project instructions

- [Implementation playbook](implementation/IMPLEMENTATION_PLAYBOOK.md)
- [M1–M6 delivery plan](implementation/REFERENCE-ADOPTION-PLAN.md#delivery-plan)
- [Open tasks and acceptance criteria](implementation/TASKS.md)
- [Reference adoption plan](implementation/REFERENCE-ADOPTION-PLAN.md)
- [AI implementation specification](implementation/AI-IMPLEMENTATION-SPEC.md)
- [Executable architecture guardrails](implementation/ARCHITECTURE-LINT.md) (current Rust/GPUI implementation)

Earlier prototype history is not published. ADRs and design documents predate the move of the Swift package to the repository root, may reference old `apps/macos/` or Tauri-prototype paths, and are partly written in Vietnamese.
