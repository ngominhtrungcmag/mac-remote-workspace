/* Private to live.c. FreeRDP 3.35.1 channel_client_post_message dispatches
 * inline with THREADING_FLAGS_DISABLE_THREADS. Only the pump writes IPC. */
static void clip_clear_local(Clipboard *clip) {
    if (clip->local) OPENSSL_clear_free(clip->local, clip->local_bytes);
    clip->local = NULL;
    clip->local_bytes = 0;
    clip->local_format = 0;
}

static void clip_clear_result(Clipboard *clip) {
    if (clip->result) OPENSSL_clear_free(clip->result, clip->result_bytes);
    clip->result = NULL;
    clip->result_bytes = 0;
}

static UINT32 clip_u32(const BYTE *p) {
    return le16(p) | ((UINT32)le16(p + 2) << 16);
}

/* Packed BITMAPINFOHEADER, BI_RGB, no palette, masks or trailing data. */
static BOOL clip_dib(const BYTE *p, UINT32 n) {
    if (!p || n < 40 || n > DIB_LIMIT || clip_u32(p) != 40 || le16(p+12) != 1 ||
        clip_u32(p+16) || clip_u32(p+32) || clip_u32(p+36)) return FALSE;
    UINT32 w = clip_u32(p+4), h = clip_u32(p+8), bits = le16(p+14);
    if (h & 0x80000000u) h = 0u - h;
    if (!w || w > 4096 || !h || h > 4096 || w*h > 2097152 ||
        (bits != 24 && bits != 32)) return FALSE;
    UINT32 bytes = ((w * (bits / 8) + 3) & ~3u) * h;
    return n == 40 + bytes && (!clip_u32(p+20) || clip_u32(p+20) == bytes);
}

/* Bound FreeRDP's reassembly before handing it any fragments. */
static BOOL clip_bound_packet(freerdp *instance, UINT16 id, const BYTE *data, size_t size,
                              UINT32 flags, size_t total) {
    Clipboard *clip = &((Live *)instance->context)->clip;
    /* FreeRDP 3.35.1 also checks cumulative lengths and fragment consistency. */
    if (print_enabled && id == freerdp_channels_get_id_by_name(instance, "rdpdr") &&
        (total > PRINT_LIMIT + 64 || size > total)) return FALSE;
    if (id == freerdp_channels_get_id_by_name(instance, CLIPRDR_SVC_CHANNEL_NAME)) {
        if (flags & CHANNEL_FLAG_FIRST) {
            clip->remaining = 0;
            if (!data || size < 8 || total < 8 || total > DIB_LIMIT + 8 || clip_u32(data+4) != total-8)
                return TRUE;
            BOOL response = le16(data) == CB_FORMAT_DATA_RESPONSE;
            size_t limit = response && clip->waiting == CF_DIB && clip->deadline ? DIB_LIMIT :
                           response ? 2*(CLIP_LIMIT+1) : CLIP_LIMIT;
            if (total-8 > limit) {
                if (response) { clip->deadline = 0; clip->stale = FALSE; }
                return TRUE;
            }
            clip->remaining = clip->total = total;
        }
        if (!data || !size || total != clip->total || size > clip->remaining ||
            (!!(flags & CHANNEL_FLAG_LAST) != (size == clip->remaining))) {
            clip->remaining = 0;
            return TRUE;
        }
        clip->remaining -= size;
    }
    return freerdp_channels_data(instance, id, data, size, flags, total);
}

static UINT clip_offer(Clipboard *clip) {
    CLIPRDR_FORMAT format = { .formatId = clip->local_format };
    CLIPRDR_FORMAT_LIST list = { .numFormats = clip->local_bytes ? 1 : 0, .formats = &format };
    return clip->channel->ClientFormatList(clip->channel, &list);
}

static UINT clip_ready(CliprdrClientContext *channel, const CLIPRDR_MONITOR_READY *event) {
    (void)event;
    Clipboard *clip = channel->custom;
    CLIPRDR_GENERAL_CAPABILITY_SET general = {
        CB_CAPSTYPE_GENERAL, CB_CAPSTYPE_GENERAL_LEN, CB_CAPS_VERSION_2, CB_USE_LONG_FORMAT_NAMES
    };
    CLIPRDR_CAPABILITIES caps = {
        .cCapabilitiesSets = 1, .capabilitySets = (CLIPRDR_CAPABILITY_SET *)&general
    };
    UINT rc = channel->ClientCapabilities(channel, &caps);
    if (rc != CHANNEL_RC_OK) return rc;
    clip->ready = TRUE;
    return clip_offer(clip);
}

static UINT clip_formats(CliprdrClientContext *channel, const CLIPRDR_FORMAT_LIST *list) {
    Clipboard *clip = channel->custom;
    clip_clear_local(clip);
    clip->remote_text = clip->remote_image = FALSE;
    for (UINT32 i = 0; i < list->numFormats; ++i) {
        if (list->formats[i].formatId == CF_UNICODETEXT) clip->remote_text = TRUE;
        if (list->formats[i].formatId == CF_DIB) clip->remote_image = TRUE;
    }
    /* The first server list may describe data copied before consent. */
    clip->changed = clip->watching && clip->seen_formats && clip->remote_text;
    clip->seen_formats = TRUE;
    if (clip->waiting) {
        if (clip->deadline) clip->stale = TRUE;
        clip->deadline = 0;
        clip_clear_result(clip);
    }
    CLIPRDR_FORMAT_LIST_RESPONSE ack = { .common.msgFlags = CB_RESPONSE_OK };
    return channel->ClientFormatListResponse(channel, &ack);
}

static UINT clip_request(CliprdrClientContext *channel, const CLIPRDR_FORMAT_DATA_REQUEST *request) {
    Clipboard *clip = channel->custom;
    BOOL allowed = clip->ready && clip->local_bytes && request->requestedFormatId == clip->local_format;
    CLIPRDR_FORMAT_DATA_RESPONSE response = {
        .common.msgFlags = allowed ? CB_RESPONSE_OK : CB_RESPONSE_FAIL,
        .common.dataLen = allowed ? clip->local_bytes : 0,
        .requestedFormatData = allowed ? clip->local : (const BYTE *)""
    };
    return channel->ClientFormatDataResponse(channel, &response);
}

static UINT32 clip_decode(const CLIPRDR_FORMAT_DATA_RESPONSE *response, char *out) {
    UINT32 bytes = response->common.dataLen;
    const BYTE *p = response->requestedFormatData;
    if (response->common.msgFlags != CB_RESPONSE_OK || !p || bytes < 4 || (bytes & 1) ||
        bytes > 2 * (CLIP_LIMIT + 1) || le16(p + bytes - 2)) return 0;
    /* Reject embedded NULs and unpaired surrogates before conversion. */
    for (UINT32 i = 0; i < bytes - 2; i += 2) {
        UINT16 c = le16(p + i);
        if (!c || (c >= 0xdc00 && c <= 0xdfff)) return 0;
        if (c >= 0xd800 && c <= 0xdbff) {
            i += 2;
            if ((le16(p + i) & 0xfc00) != 0xdc00) return 0;
        }
    }
    const WCHAR *wide = (const WCHAR *)p;
    SSIZE_T len = ConvertWCharToUtf8(wide, NULL, 0);
    if (len <= 0 || len > CLIP_LIMIT || ConvertWCharToUtf8(wide, out, CLIP_LIMIT + 1) != len ||
        !valid_utf8((const BYTE *)out, len)) return 0;
    return (UINT32)len;
}

static UINT clip_response(CliprdrClientContext *channel, const CLIPRDR_FORMAT_DATA_RESPONSE *response) {
    Clipboard *clip = channel->custom;
    if (clip->deadline && GetTickCount64() < clip->deadline && response->common.msgFlags == CB_RESPONSE_OK) {
        if (clip->waiting == CF_DIB && clip_dib(response->requestedFormatData, response->common.dataLen)) {
            clip->result = OPENSSL_memdup(response->requestedFormatData, response->common.dataLen);
            if (clip->result) clip->result_bytes = response->common.dataLen;
        } else if (clip->waiting == CF_UNICODETEXT) {
            char text[CLIP_LIMIT + 1];
            UINT32 n = clip_decode(response, text);
            if (n) clip->result = OPENSSL_memdup(text, n);
            if (clip->result) clip->result_bytes = n;
            OPENSSL_cleanse(text, sizeof(text));
        }
    }
    clip->deadline = 0;
    clip->stale = FALSE;
    return CHANNEL_RC_OK;
}

static void clip_attach(Clipboard *clip, CliprdrClientContext *channel) {
    clip->channel = channel;
    channel->custom = clip;
    channel->MonitorReady = clip_ready;
    channel->ServerFormatList = clip_formats;
    channel->ServerFormatDataRequest = clip_request;
    channel->ServerFormatDataResponse = clip_response;
}

/* A partial pipe message must not stall the FreeRDP pump indefinitely. */
static BOOL clip_read(BYTE *p, size_t n) {
    UINT64 end = GetTickCount64() + 5000;
    struct pollfd fd = { STDIN_FILENO, POLLIN, 0 };
    while (n) {
        UINT64 now = GetTickCount64();
        if (now >= end || poll(&fd, 1, (int)(end-now)) <= 0) return FALSE;
        ssize_t count = read(fd.fd, p, n);
        if (count <= 0) return FALSE;
        p += count;
        n -= (size_t)count;
    }
    return TRUE;
}

static BOOL clip_publish(Clipboard *clip, BOOL image) {
    BYTE size[4];
    if (!clip_read(size, 4)) return FALSE;
    UINT32 n = clip_u32(size);
    if (!n || n > (image ? DIB_LIMIT : CLIP_LIMIT)) return FALSE;
    BYTE *data = OPENSSL_zalloc(n + 1);
    if (!data) return FALSE;
    BOOL ok = clip_read(data, n) && (image ? clip_dib(data, n) : valid_utf8(data, n));
    if (ok && clip->enabled) {
        clip_clear_local(clip);
        if (image) {
            clip->local = data;
            data = NULL;
            clip->local_bytes = n;
            clip->local_format = CF_DIB;
        } else {
            clip->local = OPENSSL_zalloc(2*(n+1));
            SSIZE_T units = clip->local ? ConvertUtf8ToWChar((const char *)data, (WCHAR *)clip->local, n+1) : 0;
            ok = units > 0 && units <= n;
            clip->local_bytes = ok ? (UINT32)(units+1)*2 : 2*(n+1);
            clip->local_format = CF_UNICODETEXT;
            if (!ok) clip_clear_local(clip);
        }
        if (ok) {
            clip->changed = clip->remote_text = clip->remote_image = FALSE;
            if (clip->ready && clip_offer(clip) != CHANNEL_RC_OK) clip_clear_local(clip);
        }
    }
    OPENSSL_clear_free(data, n+1);
    return ok;
}

static BOOL clip_command(Live *live, BYTE type) {
    Clipboard *clip = &live->clip;
    if (type == 'X') {
        clip->watching = clip->changed = FALSE;
        clip_clear_local(clip);
        clip_clear_result(clip);
        if (clip->deadline) clip->stale = TRUE;
        clip->deadline = 0;
    } else if (type == 'A') {
        BYTE id[4];
        if (!clip_read(id, 4)) return FALSE;
        clip->watch_id = clip_u32(id);
        clip->watching = clip->enabled;
        clip->changed = FALSE;
    } else if (type == 'P' || type == 'I') {
        if (!clip_publish(clip, type == 'I')) return FALSE;
    } else {
        if (clip->waiting) return FALSE;
        clip->waiting = type == 'J' ? CF_DIB : CF_UNICODETEXT;
        if (clip->ready && !clip->stale && (type == 'J' ? clip->remote_image : clip->remote_text)) {
            CLIPRDR_FORMAT_DATA_REQUEST request = { .requestedFormatId = clip->waiting };
            if (clip->channel->ClientFormatDataRequest(clip->channel, &request) == CHANNEL_RC_OK)
                clip->deadline = GetTickCount64() + 5000;
        }
    }
    live->error = 0;
    return TRUE;
}

static BOOL clip_flush(Live *live) {
    Clipboard *clip = &live->clip;
    if (clip->deadline) {
        if (GetTickCount64() < clip->deadline) return TRUE;
        /* Responses have no request id. Drain a late answer before retrying. */
        clip->stale = TRUE;
        clip->deadline = 0;
    }
    if (clip->waiting) {
        UINT32 n = clip->result_bytes;
        BYTE header[] = { clip->waiting == CF_DIB ? 'I' : 'B', (BYTE)n, (BYTE)(n >> 8), (BYTE)(n >> 16), 0 };
        if (!emit(live->out, header, sizeof(header)) || !emit(live->out, clip->result, n)) return FALSE;
        clip_clear_result(clip);
        clip->waiting = 0;
    }
    if (clip->changed) {
        UINT32 id = clip->watch_id;
        BYTE notice[] = { 'W', (BYTE)id, (BYTE)(id>>8), (BYTE)(id>>16), (BYTE)(id>>24) };
        clip->changed = FALSE;
        if (!emit(live->out, notice, sizeof(notice))) return FALSE;
    }
    return TRUE;
}
