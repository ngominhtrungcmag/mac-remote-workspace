---
title: Mac Remote Workspace
author: Open Source Software Design
date: 26/10/2026
subtitle: Bộ tài liệu thiết kế hệ thống đầy đủ · Version 1.0
lang: vi-VN
---

# Thông tin tài liệu

**Trạng thái:** Proposed / implementation planning. **Phạm vi:** macOS-first, local-first, open source.  
**Core stack:** React 19, TypeScript, Tauri 2, Rust, SQLite, macOS Keychain.  
**Lộ trình:** P0 SSH + SFTP + host/workspaces; P1 external RDP + tunnels; P2 embedded RDP qua feasibility gate.  
**Mục đích:** dùng để trao đổi yêu cầu, lập task triển khai, kiểm thử và phê duyệt kiến trúc.  
**Giới hạn:** đây không phải code triển khai; hiệu năng và mức hỗ trợ nền tảng là mục tiêu, chưa được kiểm chứng bằng prototype.

# Hướng dẫn đọc

D01–D04: sản phẩm, yêu cầu, UX. D05–D09: kiến trúc, dữ liệu, giao thức, API, bảo mật. D10–D16: kiểm thử, phát hành, roadmap, quyết định, cộng đồng và triển khai. Các phụ lục code SQL/TypeScript được cung cấp dưới dạng file gốc trong ZIP, không chép vào tài liệu tổng hợp để giữ bản Word dễ đọc.

