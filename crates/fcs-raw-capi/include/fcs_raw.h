// Made from src/lib.rs by cbindgen: `FCS_RAW_PIN=1 cargo test -p fcs-raw-capi` writes it anew.

#ifndef FCS_RAW_H
#define FCS_RAW_H

#include <stddef.h>
#include <stdint.h>

// The interface this library has: `major << 16 | minor`. A program compiled with this header gives
// this to `fcs_open`. Within a major, functions and names are only added.
#define FCS_ABI ((1 << 16) | 1)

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
// or after it is closed. To give it a profile, a mask or a table waits for the renders under way, and
// holds up those that come after.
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

// What can be done with a photo's file, as JSON: whether it `opens`, from a `sensor`'s samples, can be saved as
// `dng`, and where changes to its `metadata` go: `copy`, by `fcs_updated`; `signed_copy`, by that if it is told
// what to do with the file's Content Credentials; or `sidecar`, and then `why`.
//
// # Safety
// As `fcs_inspect`.
int32_t fcs_capabilities(const uint8_t *bytes,
                         size_t len,
                         struct fcs_buffer *json,
                         struct fcs_buffer *message);

// A copy of a file with its metadata changed, and its picture as it was. `change` is JSON: `recipe` and `fields`
// as for `fcs_sidecar_change`; `taken`, a time such as `2026-12-31T23:59:59+01:00`, or null to take it out; `shift`, by
// how many seconds to move it; `offset`, how many minutes the camera's clock was ahead of UTC; `gps`, with
// `latitude`, `longitude` and `altitude`, or null; `credentials`, one of `refuse`, `remove` and `keep`, for a file that is
// signed; and `redact`, a list as for `fcs_export`.
//
// # Safety
// `bytes` and `change` must be good to read for their lengths; the rest to write to, or NULL.
int32_t fcs_updated(const uint8_t *bytes,
                    size_t len,
                    const uint8_t *change,
                    size_t change_len,
                    struct fcs_buffer *out,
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
// `format`, one of `jpeg`, `png`, `tiff`, `jxl` and `exr`, and if need be `quality`, `compress`, `bits`, `keep` (`all`,
// `rights` or `nothing`), `redact` (a list of `location` and `identifiers`) and `profile`. A JPEG may have `chroma`
// (`full`, `half_width` or `half`), `progressive` and `gain_map`, for how many cd/m² of an HDR display. An `exr`, and a
// `tiff` of 32 `bits`, have the scene's light, before any tone curve.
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

// Exports as `fcs_export` does, in the colours of the device whose ICC profile `icc` is: a `jpeg`, `png` or `tiff`,
// as the profile's kind allows. `options` may have `intent`, one of `relative`, `perceptual`, `saturation`
// and `absolute`, and `black_point`, true unless said. The view's `space` has no part in it.
//
// # Safety
// As `fcs_export`, and `icc` good to read for `icc_len` bytes.
int32_t fcs_export_device(const struct fcs_editor *editor,
                          const uint8_t *recipe,
                          size_t recipe_len,
                          const uint8_t *view,
                          size_t view_len,
                          const uint8_t *icc,
                          size_t icc_len,
                          const uint8_t *options,
                          size_t options_len,
                          const struct fcs_cancel *cancel,
                          struct fcs_buffer *out,
                          struct fcs_buffer *message);

// A DNG of the photo's samples, without a render. `options` is JSON, or empty: `compress`; `lens`, whether what
// the file says of its lens goes along as corrections; and `keep` and `redact` as for `fcs_export`.
//
// # Safety
// `editor` must be open, `options` good to read for `options_len` bytes, the rest to write to, or NULL.
int32_t fcs_dng(const struct fcs_editor *editor,
                const uint8_t *options,
                size_t options_len,
                struct fcs_buffer *out,
                struct fcs_buffer *message);

// Gives a photo the camera profile `dcp`, a DCP file, or takes the one it was given away if `len` is 0. One
// for another camera is refused.
//
// # Safety
// `editor` must be open, `dcp` good to read for `len` bytes, `message` to write to, or NULL.
int32_t fcs_set_profile(const struct fcs_editor *editor,
                        const uint8_t *dcp,
                        size_t len,
                        struct fcs_buffer *message);

// Gives a photo the lens profile in `file`, an Adobe LCP or a file of Lensfun's database, or takes it away if
// `len` is 0. `options` is JSON, or empty: `lens`, its name in Lensfun's; `focal_length`, `aperture`, `distance` in
// metres and `crop_factor`, in place of what the photo says; and `straighten`, for a fisheye of
// Lensfun's.
//
// # Safety
// As `fcs_set_profile`, and `options` good to read for `options_len` bytes.
int32_t fcs_set_lens(const struct fcs_editor *editor,
                     const uint8_t *file,
                     size_t len,
                     const uint8_t *options,
                     size_t options_len,
                     struct fcs_buffer *message);

// Gives a photo the lookup table in `cube`, a `.cube` file, by the name that a recipe's `lut` has, or takes it
// away if `len` is 0.
//
// # Safety
// As `fcs_set_profile`, and `name` good to read for `name_len` bytes.
int32_t fcs_set_lut(const struct fcs_editor *editor,
                    const uint8_t *name,
                    size_t name_len,
                    const uint8_t *cube,
                    size_t len,
                    struct fcs_buffer *message);

// Gives a photo a mask that a recipe calls by `name`: `width` times `height` numbers of 0 to 1, row by row, over the
// whole upright picture. NULL for `samples` takes that mask away.
//
// # Safety
// `editor` must be open, `name` good to read for `name_len` bytes, `samples` for `width * height` floats,
// `message` to write to, or NULL.
int32_t fcs_set_alpha(const struct fcs_editor *editor,
                      const uint8_t *name,
                      size_t name_len,
                      size_t width,
                      size_t height,
                      const float *samples,
                      struct fcs_buffer *message);

// Which of `count` files a recipe was made with, as JSON: `{"index": 1}`, or `{"problem": "changed"}`, one of
// `missing`, `changed`, `ambiguous` and `incompatible`. `kind` is `profile`, for DCP files; `lens`, with `options` as for
// `fcs_set_lens`; or `lut`.
//
// # Safety
// `editor` must be open; `files` and `lens` good to read for `count` pointers and lengths, and each of
// those files for its length; the texts to read; the rest to write to, or NULL.
int32_t fcs_find(const struct fcs_editor *editor,
                 const uint8_t *recipe,
                 size_t recipe_len,
                 const uint8_t *kind,
                 size_t kind_len,
                 const uint8_t *const *files,
                 const size_t *lens,
                 size_t count,
                 const uint8_t *options,
                 size_t options_len,
                 struct fcs_buffer *json,
                 struct fcs_buffer *message);

// What keeps a recipe from being rendered here as it was made, as JSON: `problems`, each with its `kind`, `name`,
// `problem` as for `fcs_find` and a `message` for people; and `colors`, whose colours the picture has: `source`,
// `name` and whether they were `given`.
//
// # Safety
// `editor` must be open, `recipe` good to read for `recipe_len` bytes, the rest to write to, or NULL.
int32_t fcs_check(const struct fcs_editor *editor,
                  const uint8_t *recipe,
                  size_t recipe_len,
                  struct fcs_buffer *json,
                  struct fcs_buffer *message);

// A recipe with what it is rendered with here, the profiles, masks and tables by their contents, as JSON
// for `fcs_check` and `fcs_find` to go by elsewhere.
//
// # Safety
// As `fcs_check`.
int32_t fcs_recorded(const struct fcs_editor *editor,
                     const uint8_t *recipe,
                     size_t recipe_len,
                     struct fcs_buffer *json,
                     struct fcs_buffer *message);

// The light a photo was taken in, by its camera, as JSON: `temperature` in kelvins and `tint`, or null if that
// is not known.
//
// # Safety
// `editor` must be open; the rest good to write to, or NULL.
int32_t fcs_as_shot(const struct fcs_editor *editor,
                    struct fcs_buffer *json,
                    struct fcs_buffer *message);

// What a recipe's `white_balance` is to be, as JSON, for a part of the picture to be grey: `width` by `height` from
// `x` and `y`, of 0 to 1 of the whole upright picture, as `fcs_to_upright` gives them.
//
// # Safety
// As `fcs_check`.
int32_t fcs_grey_card(const struct fcs_editor *editor,
                      const uint8_t *recipe,
                      size_t recipe_len,
                      float x,
                      float y,
                      float width,
                      float height,
                      struct fcs_buffer *json,
                      struct fcs_buffer *message);

// Changes a place in the picture a recipe renders, `x` and `y` of 0 to 1 of its width and height, to the same
// place in the whole upright picture, which masks, spots and grey areas are placed by.
//
// # Safety
// `editor` must be open, `recipe` good to read for `recipe_len` bytes, `x` and `y` to read and write,
// `message` to write to, or NULL.
int32_t fcs_to_upright(const struct fcs_editor *editor,
                       const uint8_t *recipe,
                       size_t recipe_len,
                       float *x,
                       float *y,
                       struct fcs_buffer *message);

// Renders as `fcs_render` does in 8 bits, and measures that: `json` has `histogram`, for red, green and blue 256
// counts each; `luminance`, 256; and `parade`, for each channel, each of `columns` columns and each level a count.
// For each pixel, a byte of `display_clipped` has which channels are at their most (1 red, 2 green, 4 blue) and
// at their least (8, 16 and 32), and one of `sensor_clipped` which the sensor clipped; that is empty for a
// file of floats.
//
// # Safety
// As `fcs_render`.
int32_t fcs_scopes(const struct fcs_editor *editor,
                   const uint8_t *recipe,
                   size_t recipe_len,
                   const uint8_t *view,
                   size_t view_len,
                   const struct fcs_cancel *cancel,
                   uint64_t ticket,
                   size_t *width,
                   size_t *height,
                   struct fcs_buffer *json,
                   struct fcs_buffer *display_clipped,
                   struct fcs_buffer *sensor_clipped,
                   struct fcs_buffer *message);

// Renders the picture as the device of the ICC profile `icc` would show it, in 8 bits of red, green and blue
// for a display. `options` is JSON, or empty: `intent` and `black_point` as for `fcs_export_device`; `paper`, whether to
// show the paper's white; `display`, the space of what it is shown on, `srgb` if not said; `far`, how many ΔE00
// out of reach is out of gamut, 2 if not said; and `paint`, a colour of three bytes to show that in.
// `out_of_gamut` has a byte for each pixel, 1 where that is.
//
// # Safety
// As `fcs_render`, and `icc` and `options` good to read for their lengths.
int32_t fcs_proof(const struct fcs_editor *editor,
                  const uint8_t *recipe,
                  size_t recipe_len,
                  const uint8_t *view,
                  size_t view_len,
                  const uint8_t *icc,
                  size_t icc_len,
                  const uint8_t *options,
                  size_t options_len,
                  const struct fcs_cancel *cancel,
                  uint64_t ticket,
                  size_t *width,
                  size_t *height,
                  struct fcs_buffer *out,
                  struct fcs_buffer *out_of_gamut,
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
