/*
 * A flat C layer over libuvc for the Android build.
 *
 * The Rust side (android.rs) only passes integers and plain pointers, so it
 * never has to mirror libuvc's structures. Frames are fetched by polling
 * (uvc_stream_get_frame), which fits the app's capture thread.
 */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <libusb.h>
#include <libuvc/libuvc.h>

#define FPV_MAX_MODES 256

enum { FPV_MJPEG = 0, FPV_YUYV = 1, FPV_UYVY = 2, FPV_NV12 = 3 };

struct fpv_mode {
    uint32_t format;   /* one of the FPV_* values above */
    uint32_t width;
    uint32_t height;
    uint32_t interval; /* frame interval in 100 ns units, as UVC states it */
};

struct fpv_uvc {
    uvc_context_t *ctx;
    uvc_device_handle_t *devh;
    uvc_stream_handle_t *strmh;
    struct fpv_mode modes[FPV_MAX_MODES];
    int mode_count;
};

static void add_mode(struct fpv_uvc *u, uint32_t format, const uvc_frame_desc_t *frame, uint32_t interval) {
    if (interval == 0 || u->mode_count >= FPV_MAX_MODES) {
        return;
    }
    struct fpv_mode *m = &u->modes[u->mode_count++];
    m->format = format;
    m->width = frame->wWidth;
    m->height = frame->wHeight;
    m->interval = interval;
}

static void collect_modes(struct fpv_uvc *u) {
    const uvc_format_desc_t *format;
    for (format = uvc_get_format_descs(u->devh); format; format = format->next) {
        uint32_t kind;
        if (format->bDescriptorSubtype == UVC_VS_FORMAT_MJPEG) {
            kind = FPV_MJPEG;
        } else if (format->bDescriptorSubtype == UVC_VS_FORMAT_UNCOMPRESSED) {
            /* The format GUID starts with the four-character code. */
            if (!memcmp(format->guidFormat, "YUY2", 4)) {
                kind = FPV_YUYV;
            } else if (!memcmp(format->guidFormat, "UYVY", 4)) {
                kind = FPV_UYVY;
            } else if (!memcmp(format->guidFormat, "NV12", 4)) {
                kind = FPV_NV12;
            } else {
                continue;
            }
        } else {
            continue;
        }

        const uvc_frame_desc_t *frame;
        for (frame = format->frame_descs; frame; frame = frame->next) {
            if (frame->intervals) {
                const uint32_t *interval;
                for (interval = frame->intervals; *interval; interval++) {
                    add_mode(u, kind, frame, *interval);
                }
            } else {
                /* A continuous range: offer the default rate and the fastest. */
                add_mode(u, kind, frame, frame->dwDefaultFrameInterval);
                if (frame->dwMinFrameInterval != frame->dwDefaultFrameInterval) {
                    add_mode(u, kind, frame, frame->dwMinFrameInterval);
                }
            }
        }
    }
}

/* Opens the device behind a file descriptor from Android's UsbDeviceConnection. */
int fpv_uvc_open(int fd, struct fpv_uvc **out) {
    struct fpv_uvc *u = calloc(1, sizeof *u);
    if (!u) {
        return UVC_ERROR_NO_MEM;
    }
    /* An Android app may not scan the USB bus; it is handed its device. */
    libusb_set_option(NULL, LIBUSB_OPTION_NO_DEVICE_DISCOVERY);

    uvc_error_t result = uvc_init(&u->ctx, NULL);
    if (result < 0) {
        free(u);
        return result;
    }
    result = uvc_wrap(fd, u->ctx, &u->devh);
    if (result < 0) {
        uvc_exit(u->ctx);
        free(u);
        return result;
    }
    collect_modes(u);
    *out = u;
    return 0;
}

int fpv_uvc_mode_count(const struct fpv_uvc *u) {
    return u->mode_count;
}

int fpv_uvc_get_mode(const struct fpv_uvc *u, int index, struct fpv_mode *out) {
    if (index < 0 || index >= u->mode_count) {
        return UVC_ERROR_INVALID_PARAM;
    }
    *out = u->modes[index];
    return 0;
}

int fpv_uvc_start(struct fpv_uvc *u, int index) {
    if (index < 0 || index >= u->mode_count || u->strmh) {
        return UVC_ERROR_INVALID_PARAM;
    }
    const struct fpv_mode *m = &u->modes[index];
    enum uvc_frame_format format =
        m->format == FPV_MJPEG ? UVC_FRAME_FORMAT_MJPEG :
        m->format == FPV_YUYV ? UVC_FRAME_FORMAT_YUYV :
        m->format == FPV_UYVY ? UVC_FRAME_FORMAT_UYVY : UVC_FRAME_FORMAT_NV12;

    uvc_stream_ctrl_t ctrl;
    /* libuvc matches the rate as 10000000 / interval in whole numbers. */
    uvc_error_t result = uvc_get_stream_ctrl_format_size(
        u->devh, &ctrl, format, (int)m->width, (int)m->height, (int)(10000000 / m->interval));
    if (result < 0) {
        return result;
    }
    result = uvc_stream_open_ctrl(u->devh, &u->strmh, &ctrl);
    if (result < 0) {
        u->strmh = NULL;
        return result;
    }
    /* No callback: frames are taken with fpv_uvc_read. */
    result = uvc_stream_start(u->strmh, NULL, NULL, 0);
    if (result < 0) {
        uvc_stream_close(u->strmh);
        u->strmh = NULL;
    }
    return result;
}

/*
 * Waits for the next frame. Returns 0 with the frame's bytes (valid until
 * the next call), 1 on timeout, a negative libuvc error if the stream died.
 */
int fpv_uvc_read(struct fpv_uvc *u, const uint8_t **data, size_t *len, int timeout_ms) {
    if (!u->strmh) {
        return UVC_ERROR_INVALID_PARAM;
    }
    uvc_frame_t *frame = NULL;
    uvc_error_t result = uvc_stream_get_frame(u->strmh, &frame, timeout_ms * 1000);
    if (result == UVC_ERROR_TIMEOUT) {
        return 1;
    }
    if (result < 0) {
        return result;
    }
    if (!frame || !frame->data || frame->data_bytes == 0) {
        return 1;
    }
    *data = frame->data;
    *len = frame->data_bytes;
    return 0;
}

void fpv_uvc_close(struct fpv_uvc *u) {
    if (!u) {
        return;
    }
    if (u->strmh) {
        uvc_stream_close(u->strmh);
    }
    uvc_close(u->devh);
    uvc_exit(u->ctx);
    free(u);
}

const char *fpv_uvc_strerror(int error) {
    return uvc_strerror((uvc_error_t)error);
}
