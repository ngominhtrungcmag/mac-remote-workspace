---
title: Mac Remote Workspace
author: Open Source Software Design
date: 26/10/2026
subtitle: Bộ tài liệu thiết kế hệ thống đầy đủ · Version 1.0
lang: vi-VN
---

# Thông tin tài liệu

**Trạng thái:** Product baseline with an accepted native implementation decision. **Phạm vi:** macOS-first, local-first, open source.
**Core stack:** Rust/GPUI, `workspace-core`, SQLite, platform credential services, and macOS system SSH services.
**Lộ trình:** P0 SSH + SFTP + host/workspaces; P1 external RDP + tunnels; P2 embedded RDP qua feasibility gate.  
**Mục đích:** dùng để trao đổi yêu cầu, lập task triển khai, kiểm thử và phê duyệt kiến trúc.  
**Implementation target:** the Rust Cargo workspace at the repository root is the sole product target. SwiftPM/Xcode and React/Tauri files are historical records. **Giới hạn:** mục tiêu hiệu năng và mức hỗ trợ nền tảng chỉ được coi là đã xác minh khi có bằng chứng kiểm thử native.

# Hướng dẫn đọc

D01–D04: sản phẩm, yêu cầu, UX. D05–D09: kiến trúc, dữ liệu, giao thức, service contracts, bảo mật. D10–D16: kiểm thử, phát hành, roadmap, quyết định, cộng đồng và triển khai. ADR-010 supersedes obsolete Tauri/React/Rust implementation choices in these extracts; see `docs/README.md` for document precedence.


ADRs and design documents predate the Rust cutover, may reference old Swift, `apps/macos/`, or Tauri-prototype paths, and are partly written in Vietnamese.

Historical evidence such as [TRACEABILITY.md](implementation/TRACEABILITY.md) retains former Swift paths and conclusions from its review date. See [README](../README.md) for current Rust commands.
