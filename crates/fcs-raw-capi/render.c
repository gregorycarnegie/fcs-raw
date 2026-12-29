/* Opens a photo and writes a small picture of it: render photo.nef picture.ppm */
#include <fcs_raw.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failed(const char *what, fcs_buffer message) {
    fprintf(stderr, "%s: %.*s\n", what, (int)message.len, (const char *)message.data);
    fcs_free(message);
    return 1;
}

int main(int count, char **args) {
    if (count != 3) {
        fprintf(stderr, "render <photo> <picture.ppm>\n");
        return 1;
    }
    FILE *file = fopen(args[1], "rb");
    if (!file || fseek(file, 0, SEEK_END) != 0) {
        perror(args[1]);
        return 1;
    }
    long len = ftell(file);
    rewind(file);
    uint8_t *bytes = len > 0 ? malloc((size_t)len) : NULL;
    if (!bytes || fread(bytes, 1, (size_t)len, file) != (size_t)len) {
        fprintf(stderr, "%s could not be read\n", args[1]);
        return 1;
    }
    fclose(file);

    struct fcs_editor *photo;
    fcs_buffer message = {0}, pixels = {0};
    if (fcs_open(FCS_ABI, bytes, (size_t)len, &photo, &message) != FCS_OK) return failed(args[1], message);
    free(bytes); /* the library keeps nothing of it */

    const char *recipe = "{\"exposure\": 0.5}", *view = "{\"longest\": 1280}";
    size_t width, height;
    if (fcs_render(photo, (const uint8_t *)recipe, strlen(recipe), (const uint8_t *)view, strlen(view), 8,
                   NULL, 0, &width, &height, &pixels, &message) != FCS_OK) return failed("render", message);
    fcs_close(photo);

    FILE *out = fopen(args[2], "wb");
    if (!out) {
        perror(args[2]);
        return 1;
    }
    fprintf(out, "P6\n%zu %zu\n255\n", width, height);
    size_t written = fwrite(pixels.data, 1, pixels.len, out);
    int bad = written != pixels.len || fclose(out) != 0;
    fcs_free(pixels);
    printf("%zu x %zu\n", width, height);
    return bad;
}
