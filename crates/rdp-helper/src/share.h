/* Private to the single-use helper. FreeRDP owns MS-RDPDR framing; this
 * MS-RDPEFS device has no write operations and never accepts a host path. */
#pragma once
#include <dirent.h>
#include <sys/stat.h>
#include <freerdp/channels/rdpdr.h>
#include <winpr/file.h>
#include <winpr/string.h>

enum { SHARE_HANDLES = 128, SHARE_READ_MAX = 1024 * 1024 };
static int share_root = -1;
static dev_t share_volume;

typedef struct {
    UINT32 id;
    int fd;
    DIR *dir;
    struct stat info;
} ShareFile;

typedef struct {
    DEVICE device;
    ShareFile files[SHARE_HANDLES];
    UINT32 sequence;
} Share;

static BOOL share_allowed(const struct stat *st) {
    return st->st_uid == geteuid() && st->st_dev == share_volume && !(st->st_mode & 0222) &&
           (S_ISDIR(st->st_mode) || (S_ISREG(st->st_mode) && st->st_nlink == 1));
}

static BOOL share_prepare(void) {
    struct stat st;
    if (stat(".", &st) || st.st_uid != geteuid() || (st.st_mode & 0077)) return FALSE;
    share_volume = st.st_dev;
    share_root = open("Share", O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    return share_root >= 0 && !fstat(share_root, &st) && share_allowed(&st);
}

static BOOL share_component(const char *name) {
    return *name && strcmp(name, ".") && strcmp(name, "..") && !strpbrk(name, "\\/:*?\"<>|");
}

/* Resolve one component per descriptor. Never follow symlinks, cross mounts,
 * open special files or resolve a second pathname after validation. */
static int share_open(char *path, struct stat *st) {
    if (*path == '\\') path++;
    int fd = openat(share_root, ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) return -1;
    if (fstat(fd, st) || !share_allowed(st) || *path == '\\') goto fail;
    while (*path) {
        char *next = strchr(path, '\\');
        if (next) *next++ = 0;
        if (!share_component(path) || fstatat(fd, path, st, AT_SYMLINK_NOFOLLOW) ||
            !share_allowed(st) || (next && !S_ISDIR(st->st_mode))) goto fail;
        const ino_t ino = st->st_ino;
        int child = openat(fd, path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
        if (child < 0) goto fail;
        close(fd);
        fd = child;
        if (fstat(fd, st) || st->st_ino != ino || !share_allowed(st)) goto fail;
        if (!next) break;
        path = next;
    }
    return fd;
fail:
    close(fd);
    return -1;
}

static void share_close(ShareFile *f) {
    if (!f->id) return;
    if (f->dir) closedir(f->dir);
    else close(f->fd);
    *f = (ShareFile){0};
}

static NTSTATUS share_create(Share *s, wStream *in, wStream *out) {
    if (Stream_GetRemainingLength(in) < 32) return STATUS_INVALID_PARAMETER;
    UINT32 access = Stream_Get_UINT32(in);
    Stream_Seek(in, 16);
    UINT32 disposition = Stream_Get_UINT32(in), options = Stream_Get_UINT32(in);
    UINT32 bytes = Stream_Get_UINT32(in);
    if (disposition != FILE_OPEN || (options & (FILE_DELETE_ON_CLOSE | FILE_OPEN_BY_FILE_ID)) ||
        (access & ~(GENERIC_READ | GENERIC_EXECUTE | FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)))
        return STATUS_ACCESS_DENIED;
    WCHAR wide[PATH_MAX];
    char path[PATH_MAX] = {0};
    if (bytes > sizeof(wide) || bytes % 2 || bytes > Stream_GetRemainingLength(in))
        return STATUS_INVALID_PARAMETER;
    size_t n = bytes / 2;
    for (size_t i = 0; i < n; ++i) {
        wide[i] = Stream_Get_UINT16(in);
        if (!wide[i] && i + 1 != n) return STATUS_INVALID_PARAMETER;
    }
    if (n && !wide[n - 1]) n--;
    if (n && ConvertWCharNToUtf8(wide, n, path, sizeof(path) - 1) <= 0)
        return STATUS_INVALID_PARAMETER;
    for (size_t i = 0; i < SHARE_HANDLES && s->sequence < UINT32_MAX; i++) {
        ShareFile *f = &s->files[i];
        if (f->id) continue;
        int fd = share_open(path, &f->info);
        if (fd < 0) return STATUS_OBJECT_NAME_NOT_FOUND;
        BOOL dir = S_ISDIR(f->info.st_mode);
        if ((dir && (options & FILE_NON_DIRECTORY_FILE)) || (!dir && (options & FILE_DIRECTORY_FILE))) {
            close(fd);
            return dir ? STATUS_FILE_IS_A_DIRECTORY : STATUS_NOT_A_DIRECTORY;
        }
        if (dir && !(f->dir = fdopendir(fd))) {
            close(fd);
            return STATUS_UNSUCCESSFUL;
        }
        f->fd = fd;
        f->id = ++s->sequence;
        Stream_Write_UINT32(out, f->id);
        Stream_Write_UINT8(out, 0);
        return STATUS_SUCCESS;
    }
    return STATUS_TOO_MANY_OPENED_FILES;
}

static UINT32 share_attrs(const struct stat *st) {
    return FILE_ATTRIBUTE_READONLY | (S_ISDIR(st->st_mode) ? FILE_ATTRIBUTE_DIRECTORY : 0);
}

static void share_times(wStream *out, const struct stat *st) {
    UINT64 time = ((UINT64)st->st_mtime + 11644473600ULL) * 10000000ULL;
    for (int i = 0; i < 4; i++) Stream_Write_UINT64(out, time);
}

static NTSTATUS share_query(ShareFile *f, UINT32 type, wStream *out) {
    UINT64 size = f->dir ? 0 : (UINT64)f->info.st_size;
    switch (type) {
    case FileBasicInformation:
        Stream_Write_UINT32(out, 36);
        share_times(out, &f->info);
        Stream_Write_UINT32(out, share_attrs(&f->info));
        break;
    case FileStandardInformation:
        Stream_Write_UINT32(out, 22);
        Stream_Write_UINT64(out, size);
        Stream_Write_UINT64(out, size);
        Stream_Write_UINT32(out, 1);
        Stream_Write_UINT8(out, 0);
        Stream_Write_UINT8(out, f->dir != NULL);
        break;
    case FileAttributeTagInformation:
        Stream_Write_UINT32(out, 8);
        Stream_Write_UINT32(out, share_attrs(&f->info));
        Stream_Write_UINT32(out, 0);
        break;
    default: return STATUS_NOT_SUPPORTED;
    }
    return STATUS_SUCCESS;
}

/* No host volume label, identifier or free space crosses the channel. */
static NTSTATUS share_volume_info(UINT32 type, wStream *out) {
    static const WCHAR label[] = {'S','h','a','r','e'};
    switch (type) {
    case FileFsVolumeInformation:
        Stream_Write_UINT32(out, 17 + sizeof(label));
        Stream_Zero(out, 12);
        Stream_Write_UINT32(out, sizeof(label));
        Stream_Write_UINT8(out, 0);
        Stream_Write(out, label, sizeof(label));
        break;
    case FileFsDeviceInformation:
        Stream_Write_UINT32(out, 8);
        Stream_Write_UINT32(out, FILE_DEVICE_DISK);
        Stream_Write_UINT32(out, FILE_READ_ONLY_DEVICE);
        break;
    case FileFsAttributeInformation:
        Stream_Write_UINT32(out, 12 + sizeof(label));
        Stream_Write_UINT32(out, FILE_READ_ONLY_VOLUME | FILE_CASE_PRESERVED_NAMES | FILE_UNICODE_ON_DISK);
        Stream_Write_UINT32(out, NAME_MAX);
        Stream_Write_UINT32(out, sizeof(label));
        Stream_Write(out, label, sizeof(label));
        break;
    case FileFsSizeInformation:
    case FileFsFullSizeInformation:
        Stream_Write_UINT32(out, type == FileFsSizeInformation ? 24 : 32);
        Stream_Zero(out, type == FileFsSizeInformation ? 16 : 24);
        Stream_Write_UINT32(out, 8);
        Stream_Write_UINT32(out, 512);
        break;
    default: return STATUS_NOT_SUPPORTED;
    }
    return STATUS_SUCCESS;
}

/* Enumeration is always bound to the open directory. The peer's search
 * pattern is never passed to a filesystem API. */
static NTSTATUS share_list(ShareFile *f, wStream *in, wStream *out) {
    if (!f->dir || Stream_GetRemainingLength(in) < 32) return STATUS_INVALID_PARAMETER;
    UINT32 type = Stream_Get_UINT32(in);
    BYTE initial = Stream_Get_UINT8(in);
    UINT32 length = Stream_Get_UINT32(in);
    Stream_Seek(in, 23);
    if (length % 2 || length > Stream_GetRemainingLength(in)) return STATUS_INVALID_PARAMETER;
    UINT32 header;
    switch (type) {
    case FileNamesInformation: header = 12; break;
    case FileDirectoryInformation: header = 64; break;
    case FileFullDirectoryInformation: header = 68; break;
    case FileBothDirectoryInformation: header = 93; break;
    default: return STATUS_NOT_SUPPORTED;
    }
    if (initial) rewinddir(f->dir);
    struct dirent *entry;
    while ((entry = readdir(f->dir))) {
        struct stat st;
        const char *name = entry->d_name;
        if (!share_component(name) || fstatat(f->fd, name, &st, AT_SYMLINK_NOFOLLOW) ||
            !share_allowed(&st)) continue;
        WCHAR wide[NAME_MAX + 1];
        SSIZE_T n = ConvertUtf8NToWChar(name, strlen(name), wide, NAME_MAX);
        if (n <= 0) continue;
        UINT32 bytes = (UINT32)n * 2;
        Stream_Write_UINT32(out, header + bytes);
        Stream_Zero(out, 8);
        if (type != FileNamesInformation) {
            share_times(out, &st);
            UINT64 size = S_ISDIR(st.st_mode) ? 0 : (UINT64)st.st_size;
            Stream_Write_UINT64(out, size);
            Stream_Write_UINT64(out, size);
            Stream_Write_UINT32(out, share_attrs(&st));
        }
        Stream_Write_UINT32(out, bytes);
        if (header > 64) Stream_Zero(out, header - 64);
        Stream_Write(out, wide, bytes);
        return STATUS_SUCCESS;
    }
    return STATUS_NO_MORE_FILES;
}

static NTSTATUS share_dispatch(Share *s, IRP *irp) {
    wStream *in = irp->input, *out = irp->output;
    if (irp->MajorFunction == IRP_MJ_CREATE) return share_create(s, in, out);
    ShareFile *f = NULL;
    for (size_t i = 0; i < SHARE_HANDLES; i++)
        if (irp->FileId && s->files[i].id == irp->FileId) f = &s->files[i];
    if (!f) return STATUS_INVALID_HANDLE;
    switch (irp->MajorFunction) {
    case IRP_MJ_CLOSE:
        share_close(f);
        Stream_Zero(out, 4);
        return STATUS_SUCCESS;
    case IRP_MJ_READ: {
        if (f->dir || Stream_GetRemainingLength(in) < 32) return STATUS_INVALID_PARAMETER;
        UINT32 len = Stream_Get_UINT32(in);
        UINT64 offset = Stream_Get_UINT64(in);
        if (len > SHARE_READ_MAX || offset > INT64_MAX - len || !Stream_EnsureRemainingCapacity(out, 4 + len))
            return STATUS_INVALID_PARAMETER;
        ssize_t n = pread(f->fd, (BYTE *)Stream_Pointer(out) + 4, len, (off_t)offset);
        if (n < 0) return STATUS_UNSUCCESSFUL;
        Stream_Write_UINT32(out, (UINT32)n);
        Stream_Seek(out, (size_t)n);
        return STATUS_SUCCESS;
    }
    case IRP_MJ_DIRECTORY_CONTROL:
        if (irp->MinorFunction != IRP_MN_QUERY_DIRECTORY) return STATUS_NOT_SUPPORTED;
        return share_list(f, in, out);
    case IRP_MJ_QUERY_INFORMATION:
    case IRP_MJ_QUERY_VOLUME_INFORMATION:
        if (Stream_GetRemainingLength(in) < 4) return STATUS_INVALID_PARAMETER;
        if (irp->MajorFunction == IRP_MJ_QUERY_INFORMATION)
            return share_query(f, Stream_Get_UINT32(in), out);
        return share_volume_info(Stream_Get_UINT32(in), out);
    default: return STATUS_ACCESS_DENIED;
    }
}

static UINT share_request(DEVICE *device, IRP *irp) {
    if (!Stream_EnsureRemainingCapacity(irp->output, 128 + NAME_MAX * 2)) return irp->Discard(irp);
    irp->IoStatus = share_dispatch((Share *)device, irp);
    if (irp->IoStatus != STATUS_SUCCESS) {
        Stream_Write_UINT32(irp->output, 0);
        if (irp->MajorFunction == IRP_MJ_CREATE || irp->MajorFunction == IRP_MJ_WRITE ||
            irp->MajorFunction == IRP_MJ_DIRECTORY_CONTROL) Stream_Write_UINT8(irp->output, 0);
    }
    return irp->Complete(irp);
}

static UINT share_free(DEVICE *device) {
    Share *s = (Share *)device;
    for (size_t i = 0; i < SHARE_HANDLES; i++) share_close(&s->files[i]);
    Stream_Free(device->data, TRUE);
    free(s);
    return CHANNEL_RC_OK;
}

static UINT VCAPITYPE share_entry(PDEVICE_SERVICE_ENTRY_POINTS ep) {
    const RDPDR_DRIVE *drive = (const RDPDR_DRIVE *)ep->device;
    if (share_root < 0 || drive->device.Type != RDPDR_DTYP_FILESYSTEM || drive->automount ||
        !drive->device.Name || strcmp(drive->device.Name, "Share") || !drive->Path ||
        strcmp(drive->Path, "Share")) return ERROR_ACCESS_DENIED;
    Share *s = calloc(1, sizeof(*s));
    if (!s) return CHANNEL_RC_NO_MEMORY;
    s->device = (DEVICE){ .type = RDPDR_DTYP_FILESYSTEM, .name = "Share",
        .data = Stream_New(NULL, sizeof("Share")), .IRPRequest = share_request, .Free = share_free };
    if (!s->device.data) { free(s); return CHANNEL_RC_NO_MEMORY; }
    Stream_Write(s->device.data, "Share", sizeof("Share"));
    UINT rc = ep->RegisterDevice(ep->devman, &s->device);
    if (rc != CHANNEL_RC_OK) share_free(&s->device);
    return rc;
}

static PVIRTUALCHANNELENTRY share_provider(LPCSTR name, LPCSTR subsystem, LPCSTR type, DWORD flags) {
    if (name && !strcmp(name, "printer")) return WINPR_FUNC_PTR_CAST(&print_entry, PVIRTUALCHANNELENTRY);
    if (name && !strcmp(name, "drive")) return WINPR_FUNC_PTR_CAST(&share_entry, PVIRTUALCHANNELENTRY);
    return freerdp_channels_load_static_addin_entry(name, subsystem, type, flags);
}

static BOOL share_load(rdpContext *ctx) {
    rdpSettings *settings = ctx->settings;
    PVIRTUALCHANNELENTRY entry = freerdp_channels_load_static_addin_entry(
        RDPDR_SVC_CHANNEL_NAME, NULL, NULL, FREERDP_ADDIN_CHANNEL_STATIC | FREERDP_ADDIN_CHANNEL_ENTRYEX);
    if (!entry || freerdp_get_current_addin_provider() != share_provider ||
        freerdp_settings_get_uint32(settings, FreeRDP_DeviceCount) != 0 ||
        !freerdp_settings_set_bool(settings, FreeRDP_DeviceRedirection, TRUE) ||
        !freerdp_settings_set_string(settings, FreeRDP_ClientHostname, "Workspace")) return FALSE;
    /* Avoid FreeRDP's asynchronous queue of complete, unconsumed write PDUs. */
    if (print_enabled && (!freerdp_settings_set_bool(settings, FreeRDP_SynchronousStaticChannels, TRUE) ||
                          !print_add(settings))) return FALSE;
    if (share_root >= 0) {
        const char *args[] = { "Share", "Share" };
        RDPDR_DEVICE *device = freerdp_device_new(RDPDR_DTYP_FILESYSTEM, 2, args);
        if (!device) return FALSE;
        if (!freerdp_device_collection_add(settings, device)) {
            freerdp_device_free(device);
            return FALSE;
        }
    }
    return freerdp_channels_client_load_ex(ctx->channels, settings,
        WINPR_FUNC_PTR_CAST(entry, PVIRTUALCHANNELENTRYEX), settings) == 0;
}
