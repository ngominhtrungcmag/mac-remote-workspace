/* Offline proof of the decoder selected for a real AVC frame. No server,
 * credentials, external codec or video fixture required. */
#include <stdio.h>
#include <string.h>
#include <freerdp/codec/h264.h>
#include <freerdp/codec/color.h>

int main(void) {
    enum { W = 1280, H = 800, STRIDE = W * 4 };
    static BYTE src[H * STRIDE], dst[H * STRIDE];
    const RECTANGLE_16 rect = { 0, 0, W, H };
    RDPGFX_H264_METABLOCK meta = { 0 };
    H264_CONTEXT *encoder = h264_context_new(TRUE), *decoder = h264_context_new(FALSE);
    BYTE *data = NULL;
    UINT32 size = 0;
    int status = 1;
    memset(src, 180, sizeof(src));
    if (!encoder || !decoder || !h264_context_reset(encoder, W, H) ||
        !h264_context_reset(decoder, W, H) ||
        avc420_compress(encoder, src, PIXEL_FORMAT_BGRA32, STRIDE, W, H, &rect,
                        &data, &size, &meta) < 0 || !data || !size ||
        avc420_decompress(decoder, data, size, dst, PIXEL_FORMAT_BGRA32, STRIDE,
                          W, H, &rect, 1) < 0 || dst[0] < 150 || dst[0] > 210)
        goto done;
    puts(h264_context_get_option(decoder, H264_CONTEXT_OPTION_HW_ACCEL)
             ? "AVC420 decoded: hardware" : "AVC420 decoded: software or hardware status unavailable");
    status = 0;
done:
    free_h264_metablock(&meta);
    h264_context_free(decoder);
    h264_context_free(encoder);
    return status;
}
