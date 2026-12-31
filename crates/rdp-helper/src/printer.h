/* One virtual MS-RDPEPC printer. Only the RDPDR handler writes the spool;
 * only the session pump emits IPC. Never enumerate printers or call CUPS. */
#pragma once
#include <freerdp/channels/rdpdr.h>
#include <winpr/file.h>
#include <pthread.h>

enum { PRINT_OPTION = 64, PRINT_LIMIT = 8 * 1024 * 1024 };
static const char print_driver[] = "Microsoft Print to PDF";
static const char print_name[] = "Workspace PDF";
static BOOL print_enabled;
static pthread_mutex_t print_mutex = PTHREAD_MUTEX_INITIALIZER;
static struct {
    enum { PRINT_IDLE, PRINT_WRITING, PRINT_READY, PRINT_SENT } state;
    UINT32 id, length;
    BYTE *bytes;
} spool;

static void print_wipe(void) {
    if (spool.bytes) {
        OPENSSL_cleanse(spool.bytes, spool.length);
        free(spool.bytes);
    }
    spool.bytes = NULL;
    spool.length = 0;
}

static BOOL print_flush(int out) {
    pthread_mutex_lock(&print_mutex);
    BOOL ready = spool.state == PRINT_READY;
    BYTE *data = spool.bytes;
    UINT32 n = spool.length;
    if (ready) {
        spool.state = PRINT_SENT;
        spool.bytes = NULL;
        spool.length = 0;
    }
    pthread_mutex_unlock(&print_mutex);
    if (!ready) return TRUE;
    /* Zero length reports a rejected format or an aborted write. */
    BYTE header[] = { 'J', (BYTE)n, (BYTE)(n >> 8), (BYTE)(n >> 16), (BYTE)(n >> 24) };
    BOOL ok = emit(out, header, sizeof(header)) && (!n || emit(out, data, n));
    if (data) { OPENSSL_cleanse(data, n); free(data); }
    return ok;
}

static BOOL print_release(void) {
    pthread_mutex_lock(&print_mutex);
    BOOL ok = spool.state == PRINT_SENT;
    if (ok) spool.state = PRINT_IDLE;
    pthread_mutex_unlock(&print_mutex);
    return ok;
}

static NTSTATUS print_dispatch(IRP *irp) {
    wStream *in = irp->input, *out = irp->output;
    BOOL current = spool.state == PRINT_WRITING && spool.id == irp->FileId;
    switch (irp->MajorFunction) {
    case IRP_MJ_CREATE:
        if (spool.state != PRINT_IDLE || spool.id == UINT32_MAX ||
            !(spool.bytes = malloc(PRINT_LIMIT))) {
            Stream_Write_UINT32(out, 0);
            return STATUS_PRINT_QUEUE_FULL;
        }
        spool.state = PRINT_WRITING;
        spool.id++;
        Stream_Write_UINT32(out, spool.id);
        return STATUS_SUCCESS;
    case IRP_MJ_WRITE:
        if (current && spool.bytes && Stream_GetRemainingLength(in) >= 32) {
            UINT32 n = Stream_Get_UINT32(in);
            Stream_Seek(in, 28); /* reserved offset and padding */
            if (n <= PRINT_LIMIT - spool.length && n == Stream_GetRemainingLength(in)) {
                Stream_Read(in, spool.bytes + spool.length, n);
                spool.length += n;
                Stream_Write_UINT32(out, n);
                Stream_Write_UINT8(out, 0);
                return STATUS_SUCCESS;
            }
        }
        if (current) print_wipe(); /* Never deliver a truncated job. */
        Stream_Write_UINT32(out, 0);
        Stream_Write_UINT8(out, 0);
        return STATUS_UNSUCCESSFUL;
    case IRP_MJ_CLOSE:
        Stream_Write_UINT32(out, 0);
        if (!current) return STATUS_INVALID_HANDLE;
        if (spool.length < 5 || memcmp(spool.bytes, "%PDF-", 5)) print_wipe();
        spool.state = PRINT_READY;
        return spool.length ? STATUS_SUCCESS : STATUS_UNSUCCESSFUL;
    case IRP_MJ_DEVICE_CONTROL:
        Stream_Write_UINT32(out, 0);
        return STATUS_SUCCESS;
    default:
        return STATUS_NOT_SUPPORTED;
    }
}

static UINT print_request(DEVICE *device, IRP *irp) {
    (void)device;
    if (!Stream_EnsureRemainingCapacity(irp->output, 5)) return irp->Discard(irp);
    pthread_mutex_lock(&print_mutex);
    irp->IoStatus = print_dispatch(irp);
    pthread_mutex_unlock(&print_mutex);
    return irp->Complete(irp);
}

static UINT print_component(DEVICE *device, UINT16 component, UINT16 packet, wStream *in) {
    /* No cache writes, remote configuration, or XPS capability. */
    (void)device; (void)component; (void)packet; (void)in;
    return CHANNEL_RC_OK;
}

static UINT print_free(DEVICE *device) {
    pthread_mutex_lock(&print_mutex);
    print_wipe();
    spool.state = PRINT_IDLE;
    pthread_mutex_unlock(&print_mutex);
    Stream_Free(device->data, TRUE);
    free(device);
    return CHANNEL_RC_OK;
}

static UINT VCAPITYPE print_entry(PDEVICE_SERVICE_ENTRY_POINTS ep) {
    const RDPDR_PRINTER *p = (const RDPDR_PRINTER *)ep->device;
    if (!print_enabled || p->device.Type != RDPDR_DTYP_PRINT || !p->device.Name ||
        strcmp(p->device.Name, print_name) || !p->DriverName || strcmp(p->DriverName, print_driver))
        return ERROR_ACCESS_DENIED;
    DEVICE *d = calloc(1, sizeof(*d));
    if (!d) return CHANNEL_RC_NO_MEMORY;
    *d = (DEVICE){ .type = RDPDR_DTYP_PRINT, .name = "PRN1", .IRPRequest = print_request,
        .CustomComponentRequest = print_component, .Free = print_free };
    wStream *s = d->data = Stream_New(NULL, 24 + 2 * (sizeof(print_driver) + sizeof(print_name)));
    if (!s) { free(d); return CHANNEL_RC_NO_MEMORY; }
    Stream_Zero(s, 12); /* non-default, driver-specific, no PnP name */
    Stream_Write_UINT32(s, 2 * sizeof(print_driver));
    Stream_Write_UINT32(s, 2 * sizeof(print_name));
    Stream_Write_UINT32(s, 0);
    for (size_t i = 0; i < sizeof(print_driver); ++i) Stream_Write_UINT16(s, (BYTE)print_driver[i]);
    for (size_t i = 0; i < sizeof(print_name); ++i) Stream_Write_UINT16(s, (BYTE)print_name[i]);
    UINT rc = ep->RegisterDevice(ep->devman, d);
    if (rc != CHANNEL_RC_OK) print_free(d);
    return rc;
}

static BOOL print_add(rdpSettings *settings) {
    const char *args[] = { print_name, print_driver };
    RDPDR_DEVICE *device = freerdp_device_new(RDPDR_DTYP_PRINT, 2, args);
    if (!device) return FALSE;
    if (freerdp_device_collection_add(settings, device)) return TRUE;
    freerdp_device_free(device);
    return FALSE;
}
