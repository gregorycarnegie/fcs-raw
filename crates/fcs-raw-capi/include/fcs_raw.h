// Made from src/lib.rs by cbindgen: `FCS_RAW_PIN=1 cargo test -p fcs-raw-capi` writes it anew.

#ifndef FCS_RAW_H
#define FCS_RAW_H

#include <stddef.h>
#include <stdint.h>

// The interface this library has: `major << 16 | minor`. A program compiled with this header gives
// this to `fcs_open`. Within a major, functions and names are only added.
#define FCS_ABI (1 << 16)

// What the functions that can fail return when all is well. On anything else only `message` is set, to text
// for people in UTF-8, and has to be freed.
#define FCS_OK 0

// The bytes are not of a photo that is known.
#define FCS_UNRECOGNIZED 1

// The file, a recipe or the interface is of a kind that this library does not do.
#define FCS_UNSUPPORTED 2

// It would take more room than is allowed.
#define FCS_TOO_LARGE 3

// The file is damaged.
#define FCS_DAMAGED 4

// The arguments make no sense, or not together.
#define FCS_INCONSISTENT 5

// The render was stopped, by its flag or a later ticket.
#define FCS_CANCELLED 6

// A file was not read or written.
#define FCS_IO 7

// Another program has changed the sidecar.
#define FCS_CHANGED 8

// An error of a kind added since this interface.
#define FCS_OTHER 99

// A panic was caught: a bug in the library.
#define FCS_PANIC 100

// Stops renders that were given it.
typedef struct fcs_cancel fcs_cancel;

// A photo that was decoded, ready to be rendered. Several threads may use one at once, but none while
// or after it is closed.
typedef struct fcs_editor fcs_editor;

// The XMP file beside a photo. One thread at a time may use one.
typedef struct fcs_sidecar fcs_sidecar;

// Bytes that belong to the library. Give each back once to `fcs_free`, and to nothing else.
typedef struct fcs_buffer {
  // The first byte, on a boundary of `align`.
  uint8_t *data;
  // How many bytes there are.
  size_t len;
  // The bytes of a sample: 1, 2 or 4.
  size_t align;
} fcs_buffer;

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

// The interface this library has: `FCS_ABI` of the header it was made with.
uint32_t fcs_abi(void);

// Gives back what the library made. A buffer whose `data` is NULL may be given too.
//
// # Safety
// `buffer` must be as the library set it, and not given back before.
void fcs_free(struct fcs_buffer buffer);

// What a photo's file holds, as JSON in `json`, without decoding its picture.
//
// # Safety
// `bytes` must be good to read for `len` bytes; `json` and `message` to write to, or NULL.
int32_t fcs_inspect(const uint8_t *bytes,
                    size_t len,
                    struct fcs_buffer *json,
                    struct fcs_buffer *message);

// What a photo's file says of it, as JSON in `json`.
//
// # Safety
// As `fcs_inspect`.
int32_t fcs_metadata(const uint8_t *bytes,
                     size_t len,
                     struct fcs_buffer *json,
                     struct fcs_buffer *message);

// Decodes a photo. `abi` is `FCS_ABI`: another major, or a later minor than the library's, is refused.
// `bytes` are not needed after.
//
// # Safety
// `bytes` must be good to read for `len` bytes; `out` and `message` to write to, or NULL.
int32_t fcs_open(uint32_t abi,
                 const uint8_t *bytes,
                 size_t len,
                 struct fcs_editor **out,
                 struct fcs_buffer *message);

// Closes a photo. NULL may be given.
//
// # Safety
// `editor` must be from `fcs_open` and not closed, and in no other call.
void fcs_close(struct fcs_editor *editor);

// The sensor's samples as decoded, row by row: 16-bit numbers, or 32-bit floats if `out`'s `align` is 4.
// `channels` is 1 for a mosaic or a grey sensor, else 3.
//
// # Safety
// `editor` must be open; the rest good to write to, or NULL.
int32_t fcs_samples(const struct fcs_editor *editor,
                    size_t *width,
                    size_t *height,
                    size_t *channels,
                    struct fcs_buffer *out,
                    struct fcs_buffer *message);

// The size a render of the whole picture has. `longest` is that of the view, or 0 for the full size.
//
// # Safety
// `editor` must be open, `recipe` good to read for `recipe_len` bytes, the rest to write to, or NULL.
int32_t fcs_size(const struct fcs_editor *editor,
                 const uint8_t *recipe,
                 size_t recipe_len,
                 size_t longest,
                 size_t *width,
                 size_t *height,
                 struct fcs_buffer *message);

// A number for the next render, as a slider moves: renders given an earlier one stop with
// `Cancelled`. 0, which is no such number, if `editor` is NULL.
//
// # Safety
// `editor` must be open, or NULL.
uint64_t fcs_ticket(const struct fcs_editor *editor);

// Renders red, green and blue of `sizeof(sample)` bytes each, row by row, to `out`.
//
// `depth` is 8 for bytes, 16 for 16-bit numbers, or 32 for floats, where 1 is white and nothing is cut.
// `recipe` is the settings as JSON, and `view` which part to render, how large and in which colours,
// such as `{"longest": 1280, "region": [0, 0, 640, 480], "space": "display_p3"}`; either may be
// empty. `cancel` may be NULL and `ticket` 0.
//
// # Safety
// `editor` must be open and `cancel` alive; the texts good to read; the rest to write to, or NULL.
int32_t fcs_render(const struct fcs_editor *editor,
                   const uint8_t *recipe,
                   size_t recipe_len,
                   const uint8_t *view,
                   size_t view_len,
                   uint32_t depth,
                   const struct fcs_cancel *cancel,
                   uint64_t ticket,
                   size_t *width,
                   size_t *height,
                   struct fcs_buffer *out,
                   struct fcs_buffer *message);

// Renders as `fcs_render` and makes a file of it, with the photo's metadata. `options` is JSON:
// `format`, one of `jpeg`, `png`, `tiff` and `jxl`, and if need be `quality`, `compress`, `bits`, `keep` (`all`,
// `rights` or `nothing`), `redact` (a list of `location` and `identifiers`) and `profile`.
//
// # Safety
// As `fcs_render`.
int32_t fcs_export(const struct fcs_editor *editor,
                   const uint8_t *recipe,
                   size_t recipe_len,
                   const uint8_t *view,
                   size_t view_len,
                   const uint8_t *options,
                   size_t options_len,
                   const struct fcs_cancel *cancel,
                   struct fcs_buffer *out,
                   struct fcs_buffer *message);

// A flag to stop renders by. Give it back to `fcs_cancel_free`.
struct fcs_cancel *fcs_cancel_new(void);

// Stops the renders that were given `cancel`, from any thread, and those that will be if `stop` is not
// 0; 0 lets it be used again.
//
// # Safety
// `cancel` must be from `fcs_cancel_new` and not freed, or NULL.
void fcs_cancel_set(const struct fcs_cancel *cancel,
                    int32_t stop);

// Frees a flag. NULL may be given.
//
// # Safety
// `cancel` must be from `fcs_cancel_new` and not freed, and no render may have it.
void fcs_cancel_free(struct fcs_cancel *cancel);

// Opens the sidecar of the photo at `photo`, a path in UTF-8, or starts one if it has none.
//
// # Safety
// `photo` must be good to read for `photo_len` bytes; `out` and `message` to write to, or NULL.
int32_t fcs_sidecar_open(const uint8_t *photo,
                         size_t photo_len,
                         struct fcs_sidecar **out,
                         struct fcs_buffer *message);

// What a sidecar has, as JSON: `recipe`, the settings, or null; and `fields`, such as `rating` and
// `keywords`.
//
// # Safety
// `sidecar` must be open; the rest good to write to, or NULL.
int32_t fcs_sidecar_read(const struct fcs_sidecar *sidecar,
                         struct fcs_buffer *json,
                         struct fcs_buffer *message);

// Changes a sidecar as JSON such as `{"recipe": {...}, "fields": {"rating": 5, "label": null}}` says:
// null takes a field out, and what is not named stays. The file is as it was until `fcs_sidecar_save`.
//
// # Safety
// `sidecar` must be open, `json` good to read for `json_len` bytes, `message` to write to, or NULL.
int32_t fcs_sidecar_change(struct fcs_sidecar *sidecar,
                           const uint8_t *json,
                           size_t json_len,
                           struct fcs_buffer *message);

// Writes a sidecar in the old one's place. If another program has changed it since it was opened,
// that is `Changed` (8), and the file is left alone: open it again and make the change to that.
//
// # Safety
// `sidecar` must be open; `message` good to write to, or NULL.
int32_t fcs_sidecar_save(struct fcs_sidecar *sidecar, struct fcs_buffer *message);

// Closes a sidecar, without saving it. NULL may be given.
//
// # Safety
// `sidecar` must be from `fcs_sidecar_open` and not closed.
void fcs_sidecar_close(struct fcs_sidecar *sidecar);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus

#endif  /* FCS_RAW_H */
