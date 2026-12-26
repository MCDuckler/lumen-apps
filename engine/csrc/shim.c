#include <stdio.h>
/* A small C surface over LibRaw and lensfun: their structs differ between versions, so Rust
 * never touches them. The decode settings are the ones the library has always been rendered
 * with (rawpy's defaults: camera white balance, no auto-brightness, no highlight recovery). */
#include <stdint.h>
#include <string.h>
#include <libraw/libraw.h>
#include <lensfun/lensfun.h>

/* color: 1 = sRGB, 4 = ProPhoto. gamma_power 1 = linear. *out must go to p3k_raw_free. */
int p3k_raw_decode(const char *path, int half, int bps, double gamma_power, double gamma_slope,
                   int color, libraw_processed_image_t **out, int *w, int *h, int *colors,
                   const void **data, size_t *size) {
    libraw_data_t *lr = libraw_init(0);
    if (!lr) return -100007;
    lr->params.use_camera_wb = 1;
    lr->params.half_size = half;
    lr->params.output_bps = bps;
    lr->params.no_auto_bright = 1;
    lr->params.gamm[0] = 1.0 / gamma_power;
    lr->params.gamm[1] = gamma_slope;
    lr->params.output_color = color;
    int err = libraw_open_file(lr, path);
    if (!err) err = libraw_unpack(lr);
    if (!err) err = libraw_dcraw_process(lr);
    if (!err) {
        *out = libraw_dcraw_make_mem_image(lr, &err);
        if (*out) {
            *w = (*out)->width;
            *h = (*out)->height;
            *colors = (*out)->colors;
            *data = (*out)->data;
            *size = (*out)->data_size;
        } else if (!err) {
            err = -100007;
        }
    }
    libraw_close(lr);
    return err;
}

void p3k_raw_free(libraw_processed_image_t *p) { libraw_dcraw_clear_mem(p); }
const char *p3k_raw_error(int err) { return libraw_strerror(err); }

typedef struct {
    int width, height, flip;
    int64_t timestamp;
    float iso, shutter, aperture, focal;
    char make[64], model[64], lens[128];
} p3k_raw_info_t;

/* Header only; no pixels are read. */
int p3k_raw_info(const char *path, p3k_raw_info_t *o) {
    libraw_data_t *lr = libraw_init(0);
    if (!lr) return -100007;
    int err = libraw_open_file(lr, path);
    if (!err) {
        memset(o, 0, sizeof *o);
        o->width = lr->sizes.width;
        o->height = lr->sizes.height;
        o->flip = lr->sizes.flip;
        o->timestamp = (int64_t)lr->other.timestamp;
        o->iso = lr->other.iso_speed;
        o->shutter = lr->other.shutter;
        o->aperture = lr->other.aperture;
        o->focal = lr->other.focal_len;
        snprintf(o->make, sizeof o->make, "%s", lr->idata.make);
        snprintf(o->model, sizeof o->model, "%s", lr->idata.model);
        snprintf(o->lens, sizeof o->lens, "%s", lr->lens.Lens);
    }
    libraw_close(lr);
    return err;
}

/* The preview the camera put into the file: a JPEG (*w = 0) or plain RGB. Freed like a decode. */
int p3k_raw_thumb(const char *path, libraw_processed_image_t **out, int *w, int *h, const void **data, size_t *size) {
    libraw_data_t *lr = libraw_init(0);
    if (!lr) return -100007;
    int err = libraw_open_file(lr, path);
    if (!err) err = libraw_unpack_thumb(lr);
    if (!err) {
        *out = libraw_dcraw_make_mem_thumb(lr, &err);
        if (*out) {
            int bitmap = (*out)->type == LIBRAW_IMAGE_BITMAP;
            if (bitmap && ((*out)->colors != 3 || (*out)->bits != 8)) err = -1;
            *w = bitmap ? (*out)->width : 0;
            *h = bitmap ? (*out)->height : 0;
            *data = (*out)->data;
            *size = (*out)->data_size;
        } else if (!err) {
            err = -100007;
        }
    }
    libraw_close(lr);
    return err;
}

typedef struct {
    int w, h, flip;
    int cfa[4];      /* colour of each 2x2 site: 0 R, 1 G, 2 B, 3 second G */
    float black[4];  /* per site */
    float white;
    float cam_xyz[9];
    float cam_mul[4];
} p3k_bayer_t;

/* The sensor's own values, visible area only. Call with px = NULL for the size. -200001: not a
 * plain Bayer sensor (X-Trans, Foveon, linear DNG). */
int p3k_raw_bayer(const char *path, p3k_bayer_t *o, uint16_t *px, size_t n) {
    libraw_data_t *lr = libraw_init(0);
    if (!lr) return -100007;
    int err = libraw_open_file(lr, path);
    if (!err) err = libraw_unpack(lr);
    if (!err && (lr->idata.filters < 1000 || lr->idata.colors != 3 || !lr->rawdata.raw_image)) err = -200001;
    if (!err) {
        const libraw_image_sizes_t *s = &lr->rawdata.sizes;
        const libraw_colordata_t *c = &lr->rawdata.color;
        memset(o, 0, sizeof *o);
        o->w = s->width;
        o->h = s->height;
        o->flip = s->flip;
        o->white = (float)c->maximum;
        for (int i = 0; i < 4; i++) {
            int y = i / 2, x = i % 2, k = libraw_COLOR(lr, y, x);
            unsigned b = c->black + c->cblack[k];
            if (c->cblack[4] && c->cblack[5]) b += c->cblack[6 + (y % c->cblack[4]) * c->cblack[5] + x % c->cblack[5]];
            o->cfa[i] = k;
            o->black[i] = (float)b;
            o->cam_mul[i] = c->cam_mul[i];
        }
        for (int i = 0; i < 9; i++) o->cam_xyz[i] = c->cam_xyz[i / 3][i % 3];
        if (px) {
            if (n != (size_t)o->w * o->h) err = -100007;
            else for (int y = 0; y < o->h; y++)
                memcpy(px + (size_t)y * o->w, (const char *)lr->rawdata.raw_image + (size_t)(y + s->top_margin) * s->raw_pitch + s->left_margin * 2, (size_t)o->w * 2);
        }
    }
    libraw_close(lr);
    return err;
}

/* ---- lensfun. Not thread-safe while loading/searching: Rust holds a lock. ---- */

lfDatabase *p3k_lens_db(void) { return lf_db_new(); }
int p3k_lens_db_file(lfDatabase *db, const char *xml) { return lf_db_load_file(db, xml) == LF_NO_ERROR; }

lfModifier *p3k_lens_modifier(lfDatabase *db, const char *make, const char *model, const char *lens,
                              float focal, float aperture, int w, int h) {
    lfModifier *m = NULL;
    const lfCamera **cams = lf_db_find_cameras(db, make, model);
    if (cams && cams[0]) {
        const lfLens **ls = lf_db_find_lenses_hd(db, cams[0], lens[0] ? "" : NULL, lens[0] ? lens : NULL, 0);
        if (ls && ls[0]) {
            m = lf_modifier_new(ls[0], cams[0]->CropFactor, w, h);
            if (m) lf_modifier_initialize(m, ls[0], LF_PF_U8, focal, aperture, 10.0f, 0.0f, LF_RECTILINEAR, ~0, 0);
        }
        lf_free(ls);
    }
    lf_free(cams);
    return m;
}

/* Source coordinates (x, y pairs) of row y; 0 when the lens has no geometry correction. */
int p3k_lens_row(lfModifier *m, int y, int w, float *xy) {
    return lf_modifier_apply_geometry_distortion(m, 0, (float)y, w, 1, xy);
}
void p3k_lens_free(lfModifier *m) { lf_modifier_destroy(m); }
