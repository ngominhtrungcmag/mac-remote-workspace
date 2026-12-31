/* Offline MS-RDPEPC spool tests. No printer APIs, transport, or PDF renderer. */
#include <assert.h>
#include <string.h>
#include <openssl/crypto.h>
#include <freerdp/freerdp.h>
#include <freerdp/client/cmdline.h>
#include <freerdp/channels/channels.h>

static BYTE result[64];
static size_t used;
static BOOL emit(int fd, void *data, size_t n) {
    assert(fd == -1 && n <= sizeof(result) - used);
    memcpy(result + used, data, n);
    used += n;
    return TRUE;
}
#include "../src/printer.h"

static NTSTATUS request(UINT32 type, UINT32 id, const char *payload, UINT32 declared) {
    BYTE buffer[128] = {0}, reply[8] = {0};
    wStream in, out;
    size_t actual = strlen(payload);
    Stream_StaticInit(&in, buffer, 32 + actual);
    Stream_StaticInit(&out, reply, sizeof(reply));
    Stream_Write_UINT32(&in, declared);
    Stream_Seek(&in, 28);
    Stream_Write(&in, payload, actual);
    Stream_ResetPosition(&in);
    IRP irp = { .input = &in, .output = &out, .MajorFunction = type, .FileId = id };
    return print_dispatch(&irp);
}

int main(void) {
    assert(!print_release());
    assert(request(IRP_MJ_CREATE, 0, "", 0) == STATUS_SUCCESS);
    assert(request(IRP_MJ_CREATE, 0, "", 0) == STATUS_PRINT_QUEUE_FULL);
    assert(request(IRP_MJ_WRITE, 2, "bad", 3) != STATUS_SUCCESS);
    assert(request(IRP_MJ_WRITE, 1, "%PD", 3) == STATUS_SUCCESS);
    assert(request(IRP_MJ_WRITE, 1, "F-", 2) == STATUS_SUCCESS);
    assert(print_flush(-1) && !used);
    assert(request(IRP_MJ_CLOSE, 1, "", 0) == STATUS_SUCCESS);
    assert(!print_release() && print_flush(-1) && print_flush(-1));
    assert(used == 10 && !memcmp(result, "J\x05\0\0\0%PDF-", 10));
    assert(request(IRP_MJ_CREATE, 0, "", 0) == STATUS_PRINT_QUEUE_FULL);
    assert(print_release() && !print_release());
    for (UINT32 id = 2; id <= 4; id++) {
        used = 0;
        assert(request(IRP_MJ_CREATE, 0, "", 0) == STATUS_SUCCESS);
        assert(request(IRP_MJ_WRITE, id, id == 2 ? "%!PS-" : "%PDF-", 5) == STATUS_SUCCESS);
        if (id == 3) assert(request(IRP_MJ_WRITE, id, "X", 2) != STATUS_SUCCESS);
        if (id == 4) {
            spool.length = PRINT_LIMIT;
            assert(request(IRP_MJ_WRITE, id, "X", 1) != STATUS_SUCCESS);
        }
        assert(request(IRP_MJ_CLOSE, id, "", 0) != STATUS_SUCCESS);
        assert(print_flush(-1) && used == 5 && !memcmp(result, "J\0\0\0\0", 5));
        assert(print_release());
    }
    return 0;
}
