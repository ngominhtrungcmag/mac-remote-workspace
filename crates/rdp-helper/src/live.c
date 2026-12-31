/* Single-use, synchronous FreeRDP 3 client. Only the duplicated pipe carries output. */
#define _DARWIN_C_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <VideoToolbox/VideoToolbox.h>

#include <openssl/pem.h>
#include <openssl/ssl.h>
#include <freerdp/addin.h>
#include <freerdp/channels/audin.h>
#include <freerdp/channels/channels.h>
#include <freerdp/channels/drdynvc.h>
#include <freerdp/channels/rdpsnd.h>
#include <freerdp/client/channels.h>
#include <freerdp/client/cliprdr.h>
#include <freerdp/client/cmdline.h>
#include <freerdp/client/disp.h>
#include <freerdp/client/rdpgfx.h>
#include <freerdp/codecs.h>
#include <freerdp/event.h>
#include <freerdp/freerdp.h>
#include <freerdp/gdi/gdi.h>
#include <freerdp/gdi/gfx.h>
#include <freerdp/input.h>
#include <freerdp/transport_io.h>
#include <winpr/synch.h>
#include <winpr/string.h>
#include <winpr/sysinfo.h>
#include <winpr/user.h>
#include <winpr/wlog.h>

enum { CONNECT = 1, AUTH, CERT, PROTOCOL, DISPLAY, NETWORK_LOST, MIC_UNAVAILABLE, MIC_BACKEND };
enum { MAX_WIDTH = 2560, MAX_HEIGHT = 1600, HYBRID = 0x02 };
enum { PLAYBACK = 0x02, ADAPTIVE_QUALITY = 0x80, MICROPHONE = 0x20 };
extern bool rw_authorize_microphone(void);
enum { CLIP_LIMIT = 65536, DIB_LIMIT = 40 + 8 * 1024 * 1024 };

typedef struct {
    CliprdrClientContext *channel;
    BOOL enabled, ready, remote_text, remote_image, stale, watching, changed, seen_formats;
    UINT32 waiting, local_format, watch_id;
    size_t remaining, total;
    UINT64 deadline;
    UINT32 local_bytes, result_bytes;
    BYTE *local, *result;
} Clipboard;

typedef struct {
    rdpContext context;
    int out;
    BYTE error;
    BOOL video;
    RdpgfxClientContext *gfx;
    pcRdpgfxCreateSurface create_surface;
    unsigned connections;
    BOOL gateway, gateway_approved, approved, dirty;
    DispClientContext *disp;
    UINT32 max_monitors;
    UINT64 max_area;
    BOOL announced, dual_announced;
    Clipboard clip;
    pTransportConnectLayer connect_layer;
} Live;

static BOOL transfer(int fd, void *data, size_t size, BOOL sending) {
    BYTE *p = data;
    while (size) {
        ssize_t n = sending ? write(fd, p, size) : read(fd, p, size);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return FALSE;
        p += n;
        size -= (size_t)n;
    }
    return TRUE;
}

static BOOL receive(void *data, size_t size) {
    return transfer(STDIN_FILENO, data, size, FALSE);
}

static BOOL emit(int out, void *data, size_t size) {
    return transfer(out, data, size, TRUE);
}

static UINT16 le16(const BYTE *p) {
    return (UINT16)(p[0] | (p[1] << 8));
}

/* Reject NUL, overlong sequences, surrogates and non-Unicode code points. */
static BOOL valid_utf8(const BYTE *p, size_t n) {
    for (size_t i = 0; i < n;) {
        BYTE c = p[i++];
        if (!c) return FALSE;
        if (c < 0x80) continue;
        if (c < 0xc2 || c > 0xf4) return FALSE;
        size_t count = c < 0xe0 ? 1 : c < 0xf0 ? 2 : 3;
        if (count > n - i || (c == 0xe0 && p[i] < 0xa0) || (c == 0xed && p[i] >= 0xa0) ||
            (c == 0xf0 && p[i] < 0x90) || (c == 0xf4 && p[i] >= 0x90)) return FALSE;
        while (count--) if ((p[i++] & 0xc0) != 0x80) return FALSE;
    }
    return TRUE;
}

#include "printer.h"
#include "clipboard.h"
#include "share.h"

static BOOL read_text(char *text, size_t capacity, BOOL optional) {
    BYTE len[2];
    if (!receive(len, 2)) return FALSE;
    size_t n = le16(len);
    if ((!optional && !n) || n >= capacity || !receive(text, n)) return FALSE;
    text[n] = 0;
    return valid_utf8((const BYTE *)text, n);
}

static BOOL valid_host(const char *host) {
    struct in6_addr addr;
    if (strchr(host, ':')) return inet_pton(AF_INET6, host, &addr) == 1;
    /* In particular, FreeRDP interprets '/' and '|' as local transports. */
    return strspn(host, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-_")
           == strlen(host);
}

/* freerdp_connect can retry transport errors even with auto-reconnect disabled. */
static rdpTransportLayer *connect_once(rdpTransport *transport, const char *host, int port,
                                       DWORD timeout) {
    Live *live = (Live *)transport_get_context(transport);
    /* HTTP RDG can open OUT and IN sockets. IN uses OUT's numeric peer
     * address; TLS still verifies GatewayHostname and the same leaf. */
    if (live->error || live->approved || live->connections >= (live->gateway ? 2u : 1u)) return NULL;
    if (live->gateway) {
        const rdpSettings *s = live->context.settings;
        if (!host || !freerdp_settings_get_bool(s, FreeRDP_GatewayEnabled) ||
            port != (int)freerdp_settings_get_uint32(s, FreeRDP_GatewayPort) ||
            (!live->connections && strcmp(host, freerdp_settings_get_string(s, FreeRDP_GatewayHostname))) ||
            (live->connections && !live->gateway_approved)) return NULL;
    }
    live->connections++;
    return live->connect_layer(transport, host, port, timeout);
}

static BOOL reject_redirect(freerdp *instance) {
    ((Live *)instance->context)->error = CERT;
    return FALSE;
}

static BOOL read_identity(Live *live, BOOL gateway) {
    rdpSettings *s = live->context.settings;
    char domain[129], user[129], password[1025];
    BOOL ok = read_text(domain, sizeof(domain), TRUE) && read_text(user, sizeof(user), FALSE) &&
              read_text(password, sizeof(password), FALSE) &&
              freerdp_settings_set_string(s, gateway ? FreeRDP_GatewayDomain : FreeRDP_Domain, domain) &&
              freerdp_settings_set_string(s, gateway ? FreeRDP_GatewayUsername : FreeRDP_Username, user) &&
              freerdp_settings_set_string(s, gateway ? FreeRDP_GatewayPassword : FreeRDP_Password, password);
    OPENSSL_cleanse(password, sizeof(password));
    OPENSSL_cleanse(user, sizeof(user));
    OPENSSL_cleanse(domain, sizeof(domain));
    return ok;
}

static int verify_leaf(freerdp *instance, const BYTE *pem, size_t length, const char *host,
                       UINT16 port, DWORD flags) {
    Live *live = (Live *)instance->context;
    rdpSettings *s = instance->context->settings;
    live->error = CERT;
    if (live->approved || !host || !pem || !length || length > INT_MAX) return 0;
    /* 3.35.1 sets both flags on RDG. Its GatewayAcceptedCert cache compares
     * the exact leaf on IN. A second callback means a change: fail closed. */
    const BOOL gateway = live->gateway && !live->gateway_approved;
    if (gateway) {
        if (flags != (VERIFY_CERT_FLAG_GATEWAY | VERIFY_CERT_FLAG_LEGACY) ||
            port != freerdp_settings_get_uint32(s, FreeRDP_GatewayPort) ||
            strcmp(host, freerdp_settings_get_string(s, FreeRDP_GatewayHostname))) return 0;
    } else if (flags || port != freerdp_settings_get_uint32(s, FreeRDP_ServerPort) ||
               strcmp(host, freerdp_settings_get_string(s, FreeRDP_ServerHostname)) ||
               freerdp_settings_get_uint32(s, FreeRDP_SelectedProtocol) != HYBRID) return 0;

    /* FreeRDP serializes the leaf first. X509_digest hashes its DER encoding. */
    BIO *bio = BIO_new_mem_buf(pem, (int)length);
    if (!bio) return 0;
    X509 *leaf = PEM_read_bio_X509(bio, NULL, NULL, NULL);
    BIO_free(bio);
    if (!leaf) return 0;
    BYTE trust[33] = { gateway ? 'G' : 'T' }, decision;
    unsigned int size = 0;
    int ok = X509_cmp_current_time(X509_get0_notBefore(leaf)) < 0 &&
             X509_cmp_current_time(X509_get0_notAfter(leaf)) > 0 &&
             X509_digest(leaf, EVP_sha256(), trust + 1, &size);
    X509_free(leaf);
    if (!ok || size != 32 || !emit(live->out, trust, sizeof(trust)) ||
        !receive(&decision, 1) || decision != 'A') return 0;

    /* Set client core geometry before NLA and the MCS Connect Initial. */
    live->error = PROTOCOL;
    if (gateway) {
        if (!read_identity(live, TRUE)) return 0;
        live->gateway_approved = TRUE;
        live->error = 0;
        return 2;
    }
    BYTE geometry[4];
    if (!receive(geometry, sizeof(geometry))) return 0;
    const UINT16 w = le16(geometry), h = le16(geometry + 2);
    if (!((w == 1280 && h == 800) || (w == 1600 && h == 900) ||
          (w == 1920 && h == 1080) || (w == 2560 && h == 1440))) return 0;
    if (!freerdp_settings_set_uint32(s, FreeRDP_DesktopWidth, w) ||
        !freerdp_settings_set_uint32(s, FreeRDP_DesktopHeight, h)) return 0;

    /* transport_connect_nla creates its identity only after this callback returns. */
    if (!read_identity(live, FALSE)) return 0;
    live->approved = TRUE;
    live->error = 0;
    return 2;
}

static BOOL begin_paint(rdpContext *ctx) {
    ctx->gdi->primary->hdc->hwnd->ninvalid = 0;
    ctx->gdi->primary->hdc->hwnd->invalid->null = TRUE;
    return TRUE;
}

static BOOL end_paint(rdpContext *ctx) {
    if (!ctx->gdi->primary->hdc->hwnd->invalid->null) ((Live *)ctx)->dirty = TRUE;
    return TRUE;
}

static BOOL valid_size(UINT32 w, UINT32 h) {
    return w && h && w <= MAX_WIDTH && h <= MAX_HEIGHT;
}

/* The general loader also enables rdpdr. Pin the subsystem and check the
 * static table before rdpsnd's internal lookup can try a shared library.
 * Settings owns the arguments until after channel termination. */
static BOOL load_playback(rdpContext *ctx) {
    const DWORD flags = FREERDP_ADDIN_CHANNEL_STATIC | FREERDP_ADDIN_CHANNEL_ENTRYEX;
    const char *const args[] = { RDPSND_CHANNEL_NAME, "sys:mac" };
    PVIRTUALCHANNELENTRY entry = freerdp_channels_load_static_addin_entry(
        RDPSND_CHANNEL_NAME, NULL, NULL, flags);
    if (!entry || !freerdp_channels_load_static_addin_entry(RDPSND_CHANNEL_NAME, "mac", NULL, flags) ||
        !freerdp_client_add_static_channel(ctx->settings, 2, args)) return FALSE;
    ADDIN_ARGV *params = freerdp_static_channel_collection_find(ctx->settings, RDPSND_CHANNEL_NAME);
    return params && freerdp_channels_client_load_ex(ctx->channels, ctx->settings,
        WINPR_FUNC_PTR_CAST(entry, PVIRTUALCHANNELENTRYEX), params) == 0;
}

static BOOL load_channels(freerdp *instance) {
    rdpContext *ctx = instance->context;
    if (freerdp_settings_get_bool(ctx->settings, FreeRDP_AudioCapture)) {
        const char *const mic[] = { AUDIN_CHANNEL_NAME, "sys:mac" };
        if (!freerdp_client_add_dynamic_channel(ctx->settings, 2, mic)) {
            ((Live *)ctx)->error = MIC_UNAVAILABLE;
            return FALSE;
        }
    }
    if ((share_root >= 0 || print_enabled) && !share_load(ctx)) return FALSE;
    if (freerdp_settings_get_bool(ctx->settings, FreeRDP_AudioPlayback) && !load_playback(ctx))
        return FALSE;
    if (((Live *)ctx)->clip.enabled) {
        PVIRTUALCHANNELENTRY clip = freerdp_channels_load_static_addin_entry(
            CLIPRDR_SVC_CHANNEL_NAME, NULL, NULL, FREERDP_ADDIN_CHANNEL_STATIC | FREERDP_ADDIN_CHANNEL_ENTRYEX);
        if (!clip || freerdp_channels_client_load_ex(ctx->channels, ctx->settings,
                WINPR_FUNC_PTR_CAST(clip, PVIRTUALCHANNELENTRYEX), ctx->settings) != 0) return FALSE;
    }
    const char *const args[] = { DISP_CHANNEL_NAME };
    const char *const gfx[] = { RDPGFX_CHANNEL_NAME };
    PVIRTUALCHANNELENTRY entry = freerdp_channels_load_static_addin_entry(
        DRDYNVC_SVC_CHANNEL_NAME, NULL, NULL, FREERDP_ADDIN_CHANNEL_STATIC | FREERDP_ADDIN_CHANNEL_ENTRYEX);
    return entry && freerdp_channels_load_static_addin_entry(DISP_CHANNEL_NAME, NULL, NULL,
                                                              FREERDP_ADDIN_CHANNEL_DYNAMIC) &&
           freerdp_client_add_dynamic_channel(ctx->settings, 1, args) &&
           (!((Live *)ctx)->video || freerdp_client_add_dynamic_channel(ctx->settings, 1, gfx)) &&
           freerdp_channels_client_load_ex(ctx->channels, ctx->settings,
               WINPR_FUNC_PTR_CAST(entry, PVIRTUALCHANNELENTRYEX), ctx->settings) == 0;
}

/* SynchronousDynamicChannels keeps callbacks on the pump thread. Only the
 * pump writes S and V, after C and outside any header/pixel transfer. */
static UINT display_caps(DispClientContext *disp, UINT32 count, UINT32 a, UINT32 b) {
    Live *live = disp->custom;
    if (live && live->disp == disp) {
        /* MS-RDPEDISP limits total area to count * a * b. Saturate before
         * the final multiply so even hostile 32-bit factors cannot wrap. */
        const UINT64 area = (UINT64)a * b;
        const UINT64 limit = MAX_WIDTH * MAX_HEIGHT;
        live->max_monitors = count;
        live->max_area = count * (area < limit ? area : limit);
    }
    return CHANNEL_RC_OK;
}

/* Bound off-screen surfaces too: these allocations precede painting into the
 * size-checked primary framebuffer. FreeRDP removes reused IDs before create. */
static UINT create_surface(RdpgfxClientContext *gfx, const RDPGFX_CREATE_SURFACE_PDU *surface) {
    Live *live = (Live *)((rdpGdi *)gfx->custom)->context;
    UINT16 *ids = NULL, count = 0;
    UINT rc = gfx->GetSurfaceIds(gfx, &ids, &count);
    free(ids);
    if (rc != CHANNEL_RC_OK || count >= 4 || !valid_size(surface->width, surface->height)) {
        live->error = DISPLAY;
        return ERROR_INVALID_DATA;
    }
    return live->create_surface(gfx, surface);
}

static void channel_connected(void *context, const ChannelConnectedEventArgs *event) {
    Live *live = context;
    if (!strcmp(event->name, RDPGFX_DVC_CHANNEL_NAME)) {
        if (!live->video || live->gfx || !live->context.gdi || !event->pInterface) {
            live->error = DISPLAY;
            return;
        }
        live->gfx = event->pInterface;
        if (!gdi_graphics_pipeline_init(live->context.gdi, live->gfx)) {
            live->error = DISPLAY;
            return;
        }
        live->create_surface = live->gfx->CreateSurface;
        live->gfx->CreateSurface = create_surface;
        return;
    }
    if (live->clip.enabled && !strcmp(event->name, CLIPRDR_SVC_CHANNEL_NAME) && event->pInterface)
        clip_attach(&live->clip, event->pInterface);
    if (strcmp(event->name, DISP_DVC_CHANNEL_NAME) || !event->pInterface) return;
    live->max_monitors = 0;
    live->max_area = 0;
    live->disp = event->pInterface;
    live->disp->custom = live;
    live->disp->DisplayControlCaps = display_caps;
}

static void channel_disconnected(void *context, const ChannelDisconnectedEventArgs *event) {
    Live *live = context;
    if (!strcmp(event->name, RDPGFX_DVC_CHANNEL_NAME) && live->gfx && live->gfx == event->pInterface) {
        gdi_graphics_pipeline_uninit(live->context.gdi, live->gfx);
        live->gfx = NULL;
        return;
    }
    if (!strcmp(event->name, CLIPRDR_SVC_CHANNEL_NAME)) {
        live->clip.channel = NULL;
        live->clip.ready = live->clip.remote_text = live->clip.remote_image = FALSE;
        live->clip.stale = live->clip.changed = live->clip.seen_formats = FALSE;
        live->clip.remaining = 0;
        live->clip.deadline = 0;
        clip_clear_result(&live->clip);
        clip_clear_local(&live->clip);
    }
    if (strcmp(event->name, DISP_DVC_CHANNEL_NAME)) return;
    live->disp = NULL;
    live->max_monitors = 0;
    live->max_area = 0;
}

static BOOL request_layout(Live *live, UINT16 w, UINT16 h, BOOL dual) {
    const UINT32 count = dual ? 2 : 1;
    const UINT32 width = count * w;
    if (w < 640 || (w & 1) || h < 480 || (dual && (h & 1)) || !valid_size(width, h)) return FALSE;
    live->error = 0;
    if (!live->disp || !live->announced || (dual && !live->dual_announced) ||
        count > live->max_monitors || width * h > live->max_area) return TRUE;
    DISPLAY_CONTROL_MONITOR_LAYOUT layout[2] = {{
        .Flags = DISPLAY_CONTROL_MONITOR_PRIMARY, .Width = w, .Height = h,
        /* Physical dimensions in mm at 96 dpi. */
        .PhysicalWidth = (w * 254 + 480) / 960, .PhysicalHeight = (h * 254 + 480) / 960,
        .DesktopScaleFactor = 100, .DeviceScaleFactor = 100
    }};
    if (dual) {
        layout[1] = layout[0];
        layout[1].Flags = 0;
        layout[1].Left = w;
    }
    UINT rc = live->disp->SendMonitorLayout(live->disp, count, layout);
    if (rc == CHANNEL_RC_OK || rc == CHANNEL_RC_NOT_OPEN) return TRUE;
    live->error = DISPLAY;
    return FALSE;
}

static BOOL resize_desktop(rdpContext *ctx) {
    UINT32 w = freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopWidth);
    UINT32 h = freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopHeight);
    if (!valid_size(w, h) || !gdi_resize(ctx->gdi, w, h)) {
        ((Live *)ctx)->error = DISPLAY;
        return FALSE;
    }
    ((Live *)ctx)->dirty = TRUE;
    return TRUE;
}

static BOOL post_connect(freerdp *instance) {
    rdpContext *ctx = instance->context;
    Live *live = (Live *)ctx;
    if (!live->approved || freerdp_settings_get_uint32(ctx->settings, FreeRDP_SelectedProtocol) != HYBRID)
        return reject_redirect(instance);
    if (!valid_size(freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopWidth),
                    freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopHeight)) ||
        !gdi_init(instance, PIXEL_FORMAT_BGRA32)) {
        live->error = DISPLAY;
        return FALSE;
    }
    ctx->update->BeginPaint = begin_paint;
    ctx->update->EndPaint = end_paint;
    ctx->update->DesktopResize = resize_desktop;
    return TRUE;
}

static BOOL send_frame(Live *live) {
    rdpGdi *gdi = live->context.gdi;
    UINT32 w = gdi->width, h = gdi->height;
    if (!valid_size(w, h) || !gdi->primary_buffer || gdi->stride < w * 4) {
        live->error = DISPLAY;
        return FALSE;
    }
    BYTE header[] = { 'F', (BYTE)w, (BYTE)(w >> 8), (BYTE)h, (BYTE)(h >> 8) };
    if (!emit(live->out, header, sizeof(header))) return FALSE;
    BYTE block[65536];
    const size_t pitch = w * 4;
    for (size_t y = 0; y < h;) {
        size_t rows = sizeof(block) / pitch;
        if (rows > h - y) rows = h - y;
        for (size_t r = 0; r < rows; ++r)
            memcpy(block + r * pitch, gdi->primary_buffer + (y + r) * gdi->stride, pitch);
        for (size_t i = 3; i < rows * pitch; i += 4) block[i] = 255;
        if (!emit(live->out, block, rows * pitch)) return FALSE;
        y += rows;
    }
    live->dirty = FALSE;
    return TRUE;
}

static BOOL handle_input(Live *live) {
    BYTE type, data[6];
    if (!receive(&type, 1) || type == 'Q') return FALSE;
    live->error = PROTOCOL;
    if (type == 'Z' && print_enabled && print_release()) {
        live->error = 0;
        return TRUE;
    }
    if (type && strchr("PGIJAX", type)) return clip_command(live, type);
    if (type != 'M' && type != 'K' && type != 'U' && type != 'R' && type != 'L') return FALSE;
    if (!receive(data, type == 'M' ? 6 : 4)) return FALSE;
    UINT16 flags = le16(data), code = le16(data + 2);
    if (type == 'R' || type == 'L') return request_layout(live, flags, code, type == 'L');
    rdpInput *input = live->context.input;
    BOOL ok;
    if (type == 'M') {
        ok = freerdp_input_send_mouse_event(input, flags, code, le16(data + 4));
    } else {
        if (flags & ~(KBD_FLAGS_DOWN | KBD_FLAGS_RELEASE | KBD_FLAGS_EXTENDED | KBD_FLAGS_EXTENDED1))
            return FALSE;
        if (type == 'K' && code > UINT8_MAX) return FALSE;
        ok = type == 'K' ? freerdp_input_send_keyboard_event(input, flags, (UINT8)code)
                         : freerdp_input_send_unicode_keyboard_event(input, flags, code);
    }
    live->error = ok ? 0 : CONNECT;
    return ok;
}

static void pump(Live *live) {
    rdpContext *ctx = &live->context;
    struct pollfd in = { STDIN_FILENO, POLLIN, 0 };
    while (!freerdp_shall_disconnect_context(ctx) && !live->error) {
        /* Service both directions even under sustained pointer motion. */
        int i = 0;
        for (; i < 32; i++) {
            int ready = poll(&in, 1, 0);
            if (ready == 0 || (ready < 0 && errno == EINTR)) break;
            if (ready < 0 || !handle_input(live)) return;
        }
        HANDLE handles[64];
        DWORD count = freerdp_get_event_handles(ctx, handles, 64);
        if (!count || WaitForMultipleObjects(count, handles, FALSE, i == 32 ? 0 : 8) == WAIT_FAILED) {
            live->error = CONNECT;
            return;
        }
        if (!freerdp_check_event_handles(ctx) || live->error) return;
        if (!clip_flush(live)) return;
        if (print_enabled && !print_flush(live->out)) return;
        if (!live->announced && live->max_area >= 640 * 480) {
            if (!emit(live->out, "S", 1)) return;
            live->announced = TRUE;
        }
        if (live->announced && !live->dual_announced && live->max_monitors >= 2 &&
            live->max_area >= 2 * 640 * 480) {
            if (!emit(live->out, "V", 1)) return;
            live->dual_announced = TRUE;
        }
        if (live->dirty && !send_frame(live)) return;
    }
}

static BOOL configure(Live *live, const char *host, UINT16 port, BYTE options) {
    rdpSettings *s = live->context.settings;
    const rdpTransportIo *defaults = freerdp_get_io_callbacks(&live->context);
    if (!defaults || !defaults->ConnectLayer) return FALSE;
    rdpTransportIo io = *defaults;
    live->connect_layer = io.ConnectLayer;
    io.ConnectLayer = connect_once;
    if (!freerdp_set_io_callbacks(&live->context, &io)) return FALSE;
    if (freerdp_register_addin_provider(share_provider, 0) != CHANNEL_RC_OK ||
        PubSub_SubscribeChannelConnected(live->context.pubSub, channel_connected) < 0 ||
        PubSub_SubscribeChannelDisconnected(live->context.pubSub, channel_disconnected) < 0) return FALSE;

    /* TlsSecurity enables standalone TLS fallback. HYBRID already wraps CredSSP in TLS. */
    const FreeRDP_Settings_Keys_Bool disabled[] = {
        FreeRDP_TlsSecurity, FreeRDP_RdpSecurity, FreeRDP_ExtSecurity, FreeRDP_AadSecurity,
        FreeRDP_RdstlsSecurity, FreeRDP_IgnoreCertificate, FreeRDP_AutoAcceptCertificate,
        FreeRDP_AutoReconnectionEnabled, FreeRDP_GatewayEnabled, FreeRDP_SupportMultitransport,
        FreeRDP_DeviceRedirection, FreeRDP_RedirectDrives, FreeRDP_RedirectHomeDrive,
        FreeRDP_RedirectSmartCards, FreeRDP_RedirectWebAuthN,
        FreeRDP_RedirectPrinters, FreeRDP_RedirectSerialPorts, FreeRDP_RedirectParallelPorts,
        FreeRDP_RemoteConsoleAudio,
        FreeRDP_AsyncUpdate, FreeRDP_BitmapCachePersistEnabled,
        FreeRDP_TransportDump, FreeRDP_DumpRemoteFx, FreeRDP_CredentialsFromStdin
    };
    for (size_t i = 0; i < sizeof(disabled) / sizeof(disabled[0]); i++)
        if (!freerdp_settings_set_bool(s, disabled[i], FALSE)) return FALSE;
    /* Fall back before negotiation. For negotiated AVC, FreeRDP lets Apple
     * select hardware or software per stream. Never reconnect with credentials. */
    live->video = live->video && VTIsHardwareDecodeSupported(kCMVideoCodecType_H264) &&
        freerdp_channels_load_static_addin_entry(RDPGFX_CHANNEL_NAME, NULL, NULL,
                                                FREERDP_ADDIN_CHANNEL_DYNAMIC) &&
        freerdp_codec_supported(&live->context, FREERDP_CODEC_AVC420, FALSE) &&
        freerdp_codec_supported(&live->context, FREERDP_CODEC_AVC444, FALSE);
    /* FreeRDP defaults both settings to automatic. Only advertise in-session
     * RTT/bandwidth detection on request; the server controls encoding. */
    const BOOL adaptive = (options & ADAPTIVE_QUALITY) != 0;
    return freerdp_settings_set_bool(s, FreeRDP_NetworkAutoDetect, adaptive) &&
           freerdp_settings_set_uint32(s, FreeRDP_ConnectionType,
               adaptive ? CONNECTION_TYPE_AUTODETECT : CONNECTION_TYPE_LAN) &&
           freerdp_settings_set_bool(s, FreeRDP_SupportGraphicsPipeline, live->video) &&
           freerdp_settings_set_bool(s, FreeRDP_GfxH264, live->video) &&
           freerdp_settings_set_bool(s, FreeRDP_GfxAVC444, live->video) &&
           (!live->video || (freerdp_settings_set_bool(s, FreeRDP_FastPathOutput, TRUE) &&
                             freerdp_settings_set_bool(s, FreeRDP_FrameMarkerCommandEnabled, TRUE))) &&
           freerdp_settings_set_string(s, FreeRDP_ServerHostname, host) &&
           freerdp_settings_set_bool(s, FreeRDP_RedirectClipboard, live->clip.enabled) &&
           freerdp_settings_set_uint32(s, FreeRDP_ClipboardFeatureMask, live->clip.enabled ?
               CLIPRDR_FLAG_LOCAL_TO_REMOTE | CLIPRDR_FLAG_REMOTE_TO_LOCAL : 0) &&
           (!live->clip.enabled || freerdp_settings_set_uint32(s, FreeRDP_ThreadingFlags,
               freerdp_settings_get_uint32(s, FreeRDP_ThreadingFlags) | THREADING_FLAGS_DISABLE_THREADS)) &&
           freerdp_settings_set_uint32(s, FreeRDP_ServerPort, port) &&
           freerdp_settings_set_string(s, FreeRDP_Username, NULL) &&
           freerdp_settings_set_string(s, FreeRDP_Domain, NULL) &&
           freerdp_settings_set_string(s, FreeRDP_Password, NULL) &&
           freerdp_settings_set_string(s, FreeRDP_TlsSecretsFile, NULL) &&
           freerdp_settings_set_string(s, FreeRDP_CertificateAcceptedFingerprints, NULL) &&
           freerdp_settings_set_uint32(s, FreeRDP_ProxyType, PROXY_TYPE_IGNORE) &&
           freerdp_settings_set_uint16(s, FreeRDP_TLSMinVersion, TLS1_2_VERSION) &&
           freerdp_settings_set_bool(s, FreeRDP_ExternalCertificateManagement, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_NegotiateSecurityLayer, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_NlaSecurity, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_Authentication, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_OldLicenseBehaviour, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_SoftwareGdi, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_AudioPlayback, (options & PLAYBACK) != 0) &&
           freerdp_settings_set_bool(s, FreeRDP_AudioCapture, (options & MICROPHONE) != 0) &&
           freerdp_settings_set_bool(s, FreeRDP_SupportDynamicChannels, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_SynchronousDynamicChannels, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_SupportDisplayControl, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_DynamicResolutionUpdate, TRUE) &&
           freerdp_settings_set_uint32(s, FreeRDP_ColorDepth, 32);
}

static BYTE connect_error(Live *live) {
    if (live->error) return live->error;
    UINT32 code = freerdp_get_last_error(&live->context);
    if (code == FREERDP_ERROR_AUTHENTICATION_FAILED || code == FREERDP_ERROR_INSUFFICIENT_PRIVILEGES ||
        (code >= FREERDP_ERROR_CONNECT_PASSWORD_EXPIRED && code <= FREERDP_ERROR_CONNECT_NO_OR_MISSING_CREDENTIALS))
        return AUTH;
    return CONNECT;
}

static BOOL configure_gateway(Live *live, const char *host, UINT16 port) {
    rdpSettings *s = live->context.settings;
    live->gateway = TRUE;
    return freerdp_settings_set_string(s, FreeRDP_GatewayHostname, host) &&
           freerdp_settings_set_uint32(s, FreeRDP_GatewayPort, port) &&
           freerdp_settings_set_bool(s, FreeRDP_GatewayUseSameCredentials, FALSE) &&
           freerdp_settings_set_bool(s, FreeRDP_GatewayBypassLocal, FALSE) &&
           freerdp_settings_set_bool(s, FreeRDP_GatewayRpcTransport, FALSE) &&
           freerdp_settings_set_bool(s, FreeRDP_GatewayUdpTransport, FALSE) &&
           freerdp_settings_set_bool(s, FreeRDP_GatewayArmTransport, FALSE) &&
           freerdp_settings_set_bool(s, FreeRDP_GatewayHttpTransport, TRUE) &&
           freerdp_settings_set_bool(s, FreeRDP_GatewayEnabled, TRUE);
}

static BYTE run_session(int out) {
    char host[254], gateway[254];
    BYTE port[2], options, gateway_port[2];
    if (!read_text(host, sizeof(host), FALSE) || !valid_host(host) || !receive(port, 2) || !le16(port) ||
        !receive(&options, 1) ||
        ((options & 4) && !share_prepare())) return PROTOCOL;
    if ((options & 16) && (!read_text(gateway, sizeof(gateway), FALSE) || !valid_host(gateway) ||
                    !receive(gateway_port, 2) || !le16(gateway_port)))
        return PROTOCOL;
    freerdp *instance = freerdp_new();
    if (!instance) return CONNECT;
    instance->ContextSize = sizeof(Live);
    instance->VerifyX509Certificate = verify_leaf;
    instance->Redirect = reject_redirect;
    instance->LoadChannels = load_channels;
    instance->PostConnect = post_connect;
    instance->PostDisconnect = gdi_free;
    BYTE error = CONNECT;
    if (freerdp_context_new(instance)) {
        Live *live = (Live *)instance->context;
        live->out = out;
        live->clip.enabled = (options & 1) != 0;
        print_enabled = (options & PRINT_OPTION) != 0;
        if (live->clip.enabled || print_enabled) instance->ReceiveChannelData = clip_bound_packet;
        live->video = (options & 8u) != 0;
        /* Check both static entries before any TCC call or network activity. */
        if ((options & MICROPHONE) &&
            (!freerdp_channels_load_static_addin_entry(AUDIN_CHANNEL_NAME, NULL, NULL,
                                                       FREERDP_ADDIN_CHANNEL_DYNAMIC) ||
             !freerdp_channels_load_static_addin_entry(AUDIN_CHANNEL_NAME, "mac", NULL, 0))) {
            error = MIC_BACKEND;
        } else if ((options & MICROPHONE) && !rw_authorize_microphone()) {
            error = MIC_UNAVAILABLE;
        } else if (configure(live, host, le16(port), options) &&
            (!(options & 16) || configure_gateway(live, gateway, le16(gateway_port)))) {
            if (freerdp_connect(instance)) {
                if (!live->approved || !live->context.gdi) live->error = CERT;
                else if (emit(out, "C", 1)) pump(live);
                error = live->error;
                if ((!error || error == CONNECT) && !freerdp_error_info(instance) &&
                    freerdp_get_last_error(&live->context) == FREERDP_ERROR_CONNECT_TRANSPORT_FAILED)
                    error = NETWORK_LOST;
                freerdp_disconnect(instance);
            } else error = connect_error(live);
        }
        clip_clear_local(&live->clip);
        clip_clear_result(&live->clip);
        OPENSSL_cleanse(&live->clip, sizeof(live->clip));
        freerdp_context_free(instance);
    }
    freerdp_free(instance);
    return error;
}

int rw_live(void) {
    int out = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
    if (out < 0) return 1;
    int sink = open("/dev/null", O_WRONLY);
    BYTE error = CONNECT;
    if (sink >= 0 && dup2(sink, STDOUT_FILENO) >= 0 && dup2(sink, STDERR_FILENO) >= 0 &&
        signal(SIGPIPE, SIG_IGN) != SIG_ERR && !setenv("WLOG_APPENDER", "CONSOLE", 1) &&
        !setenv("WLOG_LEVEL", "OFF", 1) && !unsetenv("WLOG_FILTER") && !unsetenv("SSLKEYLOGFILE") &&
        WLog_SetLogLevel(WLog_GetRoot(), WLOG_OFF)) error = run_session(out);
    if (sink > STDERR_FILENO) close(sink);
    BYTE result[] = { 'E', error };
    if (error) emit(out, result, sizeof(result));
    else emit(out, "D", 1);
    if (share_root >= 0) close(share_root);
    close(out);
    return error ? 1 : 0;
}
