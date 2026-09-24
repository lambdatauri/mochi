// Minimal C ABI over LibRaw for the Loupe preview worker.
//
// The Rust side sees only these functions. Every entry point catches C++
// exceptions so none unwinds across the FFI boundary.

#include "libraw/libraw.h"

#include <cstring>
#include <new>

extern "C" {

enum {
  LOUPE_OK = 0,
  LOUPE_NO_THUMBNAIL = -1000,
  LOUPE_EXCEPTION = -1001,
  LOUPE_UNSUPPORTED_FORMAT = -1002,
};

struct loupe_image {
  // Owned by LibRaw; release with loupe_image_free.
  void *owner;
  const unsigned char *data;
  size_t length;
  int width;
  int height;
  int colors;
  int bits;
  // 1 when data is a JPEG stream, 0 for interleaved pixels.
  int is_jpeg;
  // LibRaw orientation (0, 3, 5, 6, ...) still to apply; 0 for demosaiced
  // images, which LibRaw already oriented.
  int flip;
};

struct loupe_metadata {
  char make[64];
  char model[64];
  char lens[128];
  long long timestamp;
  float iso;
  float shutter;
  float aperture;
  float focal_length;
  int raw_width;
  int raw_height;
};

void *loupe_raw_new(unsigned max_raw_memory_mb) {
  try {
    LibRaw *raw = new LibRaw(0);
    raw->imgdata.rawparams.max_raw_memory_mb = max_raw_memory_mb;
    return raw;
  } catch (...) {
    return nullptr;
  }
}

void loupe_raw_free(void *handle) {
  try {
    delete static_cast<LibRaw *>(handle);
  } catch (...) {
  }
}

const char *loupe_raw_strerror(int code) {
  switch (code) {
  case LOUPE_NO_THUMBNAIL:
    return "no embedded preview";
  case LOUPE_EXCEPTION:
    return "LibRaw raised an exception";
  case LOUPE_UNSUPPORTED_FORMAT:
    return "unsupported image layout";
  default:
    return libraw_strerror(code);
  }
}

#ifdef _WIN32
int loupe_raw_open_wide(void *handle, const wchar_t *path) {
  try {
    return static_cast<LibRaw *>(handle)->open_file(path);
  } catch (...) {
    return LOUPE_EXCEPTION;
  }
}
#else
int loupe_raw_open(void *handle, const char *path) {
  try {
    return static_cast<LibRaw *>(handle)->open_file(path);
  } catch (...) {
    return LOUPE_EXCEPTION;
  }
}
#endif

static void copy_text(char *target, size_t size, const char *source) {
  std::strncpy(target, source, size - 1);
  target[size - 1] = '\0';
}

int loupe_raw_metadata(void *handle, loupe_metadata *out) {
  try {
    const libraw_data_t &data = static_cast<LibRaw *>(handle)->imgdata;
    std::memset(out, 0, sizeof(*out));
    copy_text(out->make, sizeof(out->make), data.idata.make);
    copy_text(out->model, sizeof(out->model), data.idata.model);
    copy_text(out->lens, sizeof(out->lens), data.lens.Lens);
    out->timestamp = static_cast<long long>(data.other.timestamp);
    out->iso = data.other.iso_speed;
    out->shutter = data.other.shutter;
    out->aperture = data.other.aperture;
    out->focal_length = data.other.focal_len;
    out->raw_width = data.sizes.raw_width;
    out->raw_height = data.sizes.raw_height;
    return LOUPE_OK;
  } catch (...) {
    return LOUPE_EXCEPTION;
  }
}

static int fill_image(LibRaw *raw, libraw_processed_image_t *image, int flip,
                      loupe_image *out) {
  std::memset(out, 0, sizeof(*out));
  if (image->type == LIBRAW_IMAGE_JPEG) {
    out->is_jpeg = 1;
  } else if (image->type != LIBRAW_IMAGE_BITMAP ||
             (image->colors != 1 && image->colors != 3) ||
             (image->bits != 8 && image->bits != 16)) {
    raw->dcraw_clear_mem(image);
    return LOUPE_UNSUPPORTED_FORMAT;
  }
  out->owner = image;
  out->data = image->data;
  out->length = image->data_size;
  out->width = image->width;
  out->height = image->height;
  out->colors = image->colors;
  out->bits = image->bits;
  out->flip = flip;
  return LOUPE_OK;
}

// The embedded preview with the most pixels among JPEG and bitmap previews.
int loupe_raw_largest_thumbnail(void *handle, loupe_image *out) {
  try {
    LibRaw *raw = static_cast<LibRaw *>(handle);
    const libraw_thumbnail_list_t &list = raw->imgdata.thumbs_list;
    int best = -1;
    long long best_pixels = 0;
    for (int index = 0; index < list.thumbcount && index < LIBRAW_THUMBNAIL_MAXCOUNT;
         ++index) {
      const libraw_thumbnail_item_t &item = list.thumblist[index];
      if (item.tformat != LIBRAW_INTERNAL_THUMBNAIL_JPEG &&
          item.tformat != LIBRAW_INTERNAL_THUMBNAIL_PPM &&
          item.tformat != LIBRAW_INTERNAL_THUMBNAIL_PPM16) {
        continue;
      }
      long long pixels = static_cast<long long>(item.twidth) * item.theight;
      if (pixels > best_pixels) {
        best = index;
        best_pixels = pixels;
      }
    }
    int flip = raw->imgdata.sizes.flip;
    int code;
    if (best >= 0) {
      code = raw->unpack_thumb_ex(best);
      unsigned short item_flip = list.thumblist[best].tflip;
      if (item_flip != 0xffff) {
        flip = item_flip;
      }
    } else {
      code = raw->unpack_thumb();
    }
    if (code != LIBRAW_SUCCESS) {
      return code == LIBRAW_NO_THUMBNAIL ? LOUPE_NO_THUMBNAIL : code;
    }
    int error = LIBRAW_SUCCESS;
    libraw_processed_image_t *image = raw->dcraw_make_mem_thumb(&error);
    if (image == nullptr) {
      return error == LIBRAW_SUCCESS ? LOUPE_NO_THUMBNAIL : error;
    }
    return fill_image(raw, image, flip, out);
  } catch (...) {
    return LOUPE_EXCEPTION;
  }
}

// Half-resolution demosaic with camera white balance, 8-bit sRGB, oriented.
int loupe_raw_half_size_image(void *handle, loupe_image *out) {
  try {
    LibRaw *raw = static_cast<LibRaw *>(handle);
    libraw_output_params_t &params = raw->imgdata.params;
    params.half_size = 1;
    params.use_camera_wb = 1;
    params.output_color = 1;
    params.output_bps = 8;
    int code = raw->unpack();
    if (code != LIBRAW_SUCCESS) {
      return code;
    }
    code = raw->dcraw_process();
    if (code != LIBRAW_SUCCESS) {
      return code;
    }
    int error = LIBRAW_SUCCESS;
    libraw_processed_image_t *image = raw->dcraw_make_mem_image(&error);
    if (image == nullptr) {
      return error == LIBRAW_SUCCESS ? LOUPE_EXCEPTION : error;
    }
    return fill_image(raw, image, 0, out);
  } catch (...) {
    return LOUPE_EXCEPTION;
  }
}

void loupe_image_free(loupe_image *image) {
  try {
    if (image->owner != nullptr) {
      LibRaw::dcraw_clear_mem(static_cast<libraw_processed_image_t *>(image->owner));
    }
  } catch (...) {
  }
  std::memset(image, 0, sizeof(*image));
}

} // extern "C"
