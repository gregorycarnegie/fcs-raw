/* A program in C that does what a photo program would, and then what it should not: run by
   check.sh under AddressSanitizer and ThreadSanitizer. client <photo> <what "parity" printed> */
#include "../include/fcs_raw.h"
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(what) \
    do { \
        if (!(what)) { \
            fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #what); \
            exit(1); \
        } \
    } while (0)

#define TEXT(s) (const uint8_t *)(s), strlen(s)

static uint64_t hashed(fcs_buffer b) {
    uint64_t h = 0xcbf29ce484222325u;
    for (size_t i = 0; i < b.len; i++) h = (h ^ b.data[i]) * 0x100000001b3u;
    return h;
}

/* Whether JSON has `part` in it; the buffer goes back. */
static int has(fcs_buffer json, const char *part) {
    char *s = malloc(json.len + 1);
    memcpy(s, json.data, json.len);
    s[json.len] = 0;
    int found = strstr(s, part) != NULL;
    if (!found) fprintf(stderr, "no %s in %s\n", part, s);
    free(s);
    fcs_free(json);
    return found;
}

/* The file at `path` with `more` after it, for the caller to free. */
static uint8_t *beside(const char *path, const char *more, size_t *len) {
    char name[4096];
    CHECK(snprintf(name, sizeof name, "%s%s", path, more) < (int)sizeof name);
    FILE *f = fopen(name, "rb");
    CHECK(f);
    fseek(f, 0, SEEK_END);
    *len = (size_t)ftell(f);
    rewind(f);
    uint8_t *bytes = malloc(*len);
    CHECK(fread(bytes, 1, *len, f) == *len);
    fclose(f);
    return bytes;
}

static struct fcs_editor *editor;
static const char *RECIPE = "{\"version\":2,\"exposure\":0.5}";

static void *renders(void *own) {
    uint64_t *hash = own;
    for (int i = 0; i < 8; i++) {
        size_t w, h;
        fcs_buffer out;
        CHECK(fcs_render(editor, TEXT(RECIPE), TEXT("{\"longest\":150}"), 8, NULL, 0, &w, &h, &out, NULL) == 0);
        CHECK(w == 150 && out.len == w * h * 3 && out.align == 1);
        CHECK(*hash == 0 || *hash == hashed(out));
        *hash = hashed(out);
        fcs_free(out);
    }
    return NULL;
}

/* Renders until it is stopped. */
static void *stopped(void *cancel) {
    int code;
    do {
        fcs_buffer out, message = {0};
        code = fcs_render(editor, TEXT(RECIPE), NULL, 0, 16, cancel, 0, NULL, NULL, &out, &message);
        if (code == 0) fcs_free(out);
        fcs_free(message);
    } while (code == 0);
    CHECK(code == 6);
    return NULL;
}

int main(int count, char **args) {
    CHECK(count == 3);
    size_t len;
    uint8_t *bytes = beside(args[1], "", &len);

    fcs_buffer out, message = {0};
    CHECK(fcs_abi() == FCS_ABI);
    CHECK(fcs_inspect(bytes, len, &out, NULL) == 0 && has(out, "\"model\":\"One\""));
    CHECK(fcs_metadata(bytes, len, &out, NULL) == 0 && has(out, "\"make\":\"Acme\""));
    CHECK(fcs_inspect(TEXT("no photo at all"), &out, &message) == 1);
    CHECK(message.len > 0);
    fcs_free(message);

    /* Another major, a later minor, no place for it, and no bytes. */
    CHECK(fcs_open(FCS_ABI + (1 << 16), bytes, len, &editor, NULL) == 2);
    CHECK(fcs_open(FCS_ABI + 1, bytes, len, &editor, NULL) == 2);
    CHECK(fcs_open(FCS_ABI, bytes, len, NULL, NULL) == 5);
    CHECK(fcs_open(FCS_ABI, NULL, 0, &editor, NULL) != 0);
    CHECK(fcs_open(FCS_ABI, bytes, len, &editor, NULL) == 0);
    /* What can be done with the file, and a copy with other metadata. */
    CHECK(fcs_capabilities(bytes, len, &out, NULL) == 0 && has(out, "\"metadata\":\"copy\""));
    CHECK(fcs_capabilities(TEXT("no photo at all"), &out, NULL) != 0);
    const char *changed = "{\"fields\":{\"rating\":4},\"taken\":\"2026-12-31T23:59:59+01:00\"}";
    fcs_buffer copy;
    CHECK(fcs_updated(bytes, len, TEXT(changed), &copy, NULL) == 0);
    CHECK(fcs_metadata(copy.data, copy.len, &out, NULL) == 0 && has(out, "2026-12-31T23:59:59+01:00"));
    CHECK(fcs_updated(bytes, len, TEXT("{\"taken\":null,\"shift\":1}"), &out, NULL) == 5);
    CHECK(fcs_updated(bytes, len, TEXT("{\"redact\":[\"everything\"]}"), &out, NULL) == 5);
    /* The library keeps nothing of what it was lent. */
    memset(bytes, 0, len);
    free(bytes);

    /* The same samples as Rust has, at each depth, whole and in part. */
    size_t w, h, channels;
    CHECK(fcs_size(editor, TEXT(RECIPE), 0, &w, &h, NULL) == 0 && w == 301 && h == 200);
    char found[512];
    size_t at = 0;
    const char *view = "{\"region\":[10,20,101,77],\"space\":\"display_p3\"}";
    for (uint32_t depth = 8; depth <= 32; depth *= 2) {
        CHECK(fcs_render(editor, TEXT(RECIPE), TEXT(view), depth, NULL, 0, &w, &h, &out, NULL) == 0);
        CHECK(w == 101 && h == 77 && out.align == depth / 8 && (uintptr_t)out.data % out.align == 0);
        at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
        fcs_free(out);
    }
    CHECK(fcs_samples(editor, &w, &h, &channels, &out, NULL) == 0);
    CHECK(w == 301 && h == 200 && channels == 3 && out.align == 2);
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
    fcs_free(out);
    /* Without losses, the file is made the same each time too. */
    const char *png = "{\"format\":\"png\",\"keep\":\"rights\",\"redact\":[\"location\"]}";
    CHECK(fcs_export(editor, TEXT(RECIPE), TEXT(view), TEXT(png), NULL, &out, NULL) == 0);
    CHECK(memcmp(out.data, "\x89PNG", 4) == 0);
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
    fcs_free(out);

    /* A recipe that names what the editor has not been given yet. */
    const char *all = "{\"version\":2,\"exposure\":0.5,\"profile\":\"House\","
                      "\"color\":{\"lut\":{\"name\":\"look\",\"amount\":0.5}},"
                      "\"local\":[{\"mask\":{\"shapes\":[{\"kind\":{\"alpha\":{\"name\":\"sky\"}}}]},\"exposure\":1}]}";
    const char *small = "{\"longest\":150}";
    CHECK(fcs_render(editor, TEXT(all), TEXT(small), 8, NULL, 0, NULL, NULL, NULL, NULL) == 5);
    CHECK(fcs_check(editor, TEXT(all), &out, NULL) == 0 && has(out, "\"kind\":\"lut\""));
    CHECK(fcs_check(editor, TEXT(all), &out, NULL) == 0 && has(out, "\"problem\":\"missing\""));
    CHECK(fcs_check(editor, TEXT(RECIPE), &out, NULL) == 0 && has(out, "\"problems\":[]"));
    size_t dcp_len, xml_len, cube_len, icc_len;
    uint8_t *dcp = beside(args[1], ".dcp", &dcp_len), *xml = beside(args[1], ".xml", &xml_len);
    uint8_t *cube = beside(args[1], ".cube", &cube_len), *icc = beside(args[1], ".icc", &icc_len);
    const char *lens = "{\"lens\":\"Zoom\",\"focal_length\":35,\"aperture\":4,\"distance\":10,\"crop_factor\":1}";
    const float mask[6] = {0, 0.5f, 1, 1, 0.25f, 0};
    CHECK(fcs_set_profile(editor, dcp, dcp_len, NULL) == 0);
    CHECK(fcs_set_lens(editor, xml, xml_len, TEXT(lens), NULL) == 0);
    CHECK(fcs_set_lut(editor, TEXT("look"), cube, cube_len, NULL) == 0);
    CHECK(fcs_set_alpha(editor, TEXT("sky"), 3, 2, mask, NULL) == 0);
    CHECK(fcs_check(editor, TEXT(all), &out, NULL) == 0 && has(out, "\"problems\":[]"));
    /* Mistakes, which leave what there was. */
    CHECK(fcs_set_profile(editor, xml, xml_len, NULL) != 0);
    CHECK(fcs_set_lens(editor, xml, xml_len, TEXT("{\"lens\":\"None\",\"focal_length\":35,\"aperture\":4}"), NULL) != 0);
    CHECK(fcs_set_lut(editor, TEXT("look"), xml, xml_len, NULL) != 0);
    CHECK(fcs_set_alpha(editor, TEXT("sky"), SIZE_MAX, 2, mask, NULL) == 3);
    CHECK(fcs_set_alpha(editor, TEXT("sky"), 0, 2, mask, NULL) == 5);

    fcs_buffer above, sensor;
    CHECK(fcs_render(editor, TEXT(all), TEXT(small), 8, NULL, 0, &w, &h, &out, NULL) == 0);
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
    fcs_free(out);
    CHECK(fcs_scopes(editor, TEXT(all), TEXT(small), NULL, 0, &w, &h, &out, &above, &sensor, NULL) == 0);
    CHECK(above.len == w * h && sensor.len == w * h && has(out, "\"columns\":150"));
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(above));
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(sensor));
    fcs_free(above);
    fcs_free(sensor);
    CHECK(fcs_proof(editor, TEXT(all), TEXT(small), icc, icc_len, NULL, 0, NULL, 0, &w, &h, &out, &above, NULL) == 0);
    CHECK(out.len == w * h * 3 && above.len == w * h);
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(above));
    fcs_free(out);
    fcs_free(above);
    CHECK(fcs_proof(editor, NULL, 0, NULL, 0, xml, xml_len, NULL, 0, NULL, 0, NULL, NULL, NULL, NULL, NULL) != 0);
    CHECK(fcs_proof(editor, NULL, 0, NULL, 0, icc, icc_len, TEXT("{\"intent\":\"best\"}"), NULL, 0, NULL, NULL, NULL, NULL, NULL) == 5);
    CHECK(fcs_export_device(editor, TEXT(all), TEXT(small), icc, icc_len, TEXT("{\"format\":\"png\"}"), NULL, &out, NULL) == 0);
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
    fcs_free(out);
    CHECK(fcs_export(editor, TEXT(all), TEXT(small), TEXT("{\"format\":\"jpeg\",\"gain_map\":1000}"), NULL, &out, NULL) == 0);
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
    fcs_free(out);
    CHECK(fcs_dng(editor, TEXT("{\"compress\":true}"), &out, NULL) == 0);
    at += (size_t)sprintf(found + at, "%016llx ", (unsigned long long)hashed(out));
    CHECK(fcs_inspect(out.data, out.len, &above, NULL) == 0 && has(above, "\"format\":\"Dng\""));
    fcs_free(out);
    sprintf(found + at, "%016llx", (unsigned long long)hashed(copy));
    fcs_free(copy);

    /* Its record says which files it was made with, wherever it goes. */
    fcs_buffer record;
    CHECK(fcs_recorded(editor, TEXT(all), &record, NULL) == 0);
    const uint8_t *files[2] = {xml, dcp};
    size_t lens_of[2] = {xml_len, dcp_len};
    CHECK(fcs_find(editor, record.data, record.len, TEXT("profile"), files + 1, lens_of + 1, 1, NULL, 0, &out, NULL) == 0);
    CHECK(has(out, "\"index\":0"));
    CHECK(fcs_find(editor, record.data, record.len, TEXT("lens"), files, lens_of, 1, TEXT(lens), &out, NULL) == 0);
    CHECK(has(out, "\"index\":0"));
    CHECK(fcs_find(editor, record.data, record.len, TEXT("profile"), NULL, NULL, 0, NULL, 0, &out, NULL) == 0);
    CHECK(has(out, "\"problem\":\"missing\""));
    CHECK(fcs_find(editor, record.data, record.len, TEXT("lut"), NULL, NULL, 1, NULL, 0, &out, NULL) == 5);
    CHECK(fcs_find(editor, record.data, record.len, TEXT("cat"), NULL, NULL, 0, NULL, 0, &out, NULL) == 5);
    fcs_free(record);

    /* Places and light. */
    float x = 0.25f, y = 0.5f;
    CHECK(fcs_to_upright(editor, TEXT("{\"version\":2,\"frame\":{\"crop\":[0.5,0,0.5,1]}}"), &x, &y, NULL) == 0);
    CHECK(x > 0.62f && x < 0.63f && y == 0.5f);
    CHECK(fcs_to_upright(editor, NULL, 0, NULL, &y, NULL) == 5);
    CHECK(fcs_as_shot(editor, &out, NULL) == 0 && has(out, "\"temperature\":"));
    CHECK(fcs_grey_card(editor, NULL, 0, 0.5f, 0.01f, 0.01f, 0.08f, &out, NULL) == 0 && has(out, "\""));
    CHECK(fcs_grey_card(editor, NULL, 0, 0.5f, 0.5f, 0.6f, 0.1f, &out, NULL) == 5);

    /* All taken away again. */
    CHECK(fcs_set_profile(editor, NULL, 0, NULL) == 0);
    CHECK(fcs_set_lens(editor, NULL, 0, NULL, 0, NULL) == 0);
    CHECK(fcs_set_lut(editor, NULL, 0, NULL, 0, NULL) == 0);
    CHECK(fcs_set_alpha(editor, TEXT("sky"), 0, 0, NULL, NULL) == 0);
    CHECK(fcs_check(editor, TEXT(all), &out, NULL) == 0 && has(out, "\"kind\":\"profile\""));
    if (strcmp(found, args[2]) != 0) {
        fprintf(stderr, "C has   %s\nRust has %s\n", found, args[2]);
        return 1;
    }

    /* Mistakes are numbers and a message, and every pointer may be NULL. */
    CHECK(fcs_render(NULL, NULL, 0, NULL, 0, 8, NULL, 0, NULL, NULL, NULL, &message) == 5);
    fcs_free(message);
    CHECK(fcs_render(editor, NULL, 0, NULL, 0, 8, NULL, 0, NULL, NULL, NULL, NULL) == 0);
    CHECK(fcs_render(editor, NULL, 0, NULL, 0, 9, NULL, 0, NULL, NULL, NULL, NULL) == 5);
    CHECK(fcs_render(editor, TEXT("\xff"), NULL, 0, 8, NULL, 0, NULL, NULL, NULL, NULL) == 5);
    CHECK(fcs_render(editor, TEXT("{\"version\":999}"), NULL, 0, 8, NULL, 0, NULL, NULL, NULL, NULL) == 2);
    CHECK(fcs_render(editor, NULL, 0, TEXT("{\"space\":\"nowhere\"}"), 8, NULL, 0, NULL, NULL, NULL, NULL) == 5);
    CHECK(fcs_export(editor, NULL, 0, NULL, 0, TEXT("{\"format\":\"gif\"}"), NULL, &out, NULL) == 5);

    /* Several threads at one editor, which is given a mask meanwhile. */
    pthread_t threads[4];
    uint64_t hashes[4] = {0};
    for (int i = 0; i < 4; i++) CHECK(pthread_create(&threads[i], NULL, renders, &hashes[i]) == 0);
    for (int i = 0; i < 20; i++) CHECK(fcs_set_alpha(editor, TEXT("sky"), 3, 2, i % 2 ? NULL : mask, NULL) == 0);
    for (int i = 0; i < 4; i++) pthread_join(threads[i], NULL);
    for (int i = 1; i < 4; i++) CHECK(hashes[i] == hashes[0]);

    /* Stopped from another thread, and by a later ticket. */
    struct fcs_cancel *cancel = fcs_cancel_new();
    pthread_t one;
    CHECK(pthread_create(&one, NULL, stopped, cancel) == 0);
    fcs_cancel_set(cancel, 1);
    pthread_join(one, NULL);
    fcs_cancel_free(cancel);
    uint64_t old = fcs_ticket(editor), new = fcs_ticket(editor);
    CHECK(fcs_render(editor, NULL, 0, NULL, 0, 8, NULL, old, NULL, NULL, NULL, NULL) == 6);
    CHECK(fcs_render(editor, NULL, 0, NULL, 0, 8, NULL, new, NULL, NULL, NULL, NULL) == 0);
    fcs_close(editor);

    /* A sidecar that two programs change. */
    struct fcs_sidecar *mine, *theirs;
    CHECK(fcs_sidecar_open(TEXT(args[1]), &mine, NULL) == 0);
    CHECK(fcs_sidecar_open(TEXT(args[1]), &theirs, NULL) == 0);
    CHECK(fcs_sidecar_change(theirs, TEXT("{\"fields\":{\"rating\":2,\"keywords\":[\"sea\"]}}"), NULL) == 0);
    CHECK(fcs_sidecar_save(theirs, NULL) == 0);
    const char *change = "{\"recipe\":{\"version\":2,\"exposure\":0.5},\"fields\":{\"rating\":5}}";
    CHECK(fcs_sidecar_change(mine, TEXT(change), NULL) == 0);
    CHECK(fcs_sidecar_save(mine, &message) == 8);
    fcs_free(message);
    fcs_sidecar_close(mine);
    CHECK(fcs_sidecar_open(TEXT(args[1]), &mine, NULL) == 0);
    CHECK(fcs_sidecar_change(mine, TEXT("{\"fields\":{\"nonsense\":1}}"), NULL) == 5);
    CHECK(fcs_sidecar_change(mine, TEXT(change), NULL) == 0);
    CHECK(fcs_sidecar_save(mine, NULL) == 0);
    CHECK(fcs_sidecar_read(mine, &out, NULL) == 0 && has(out, "\"sea\""));
    CHECK(fcs_sidecar_read(mine, &out, NULL) == 0 && has(out, "\"exposure\":0.5"));
    CHECK(fcs_sidecar_read(mine, &out, NULL) == 0 && has(out, "\"rating\":5"));
    fcs_sidecar_close(mine);
    fcs_sidecar_close(theirs);

    free(dcp);
    free(xml);
    free(cube);
    free(icc);

    fcs_close(NULL);
    fcs_sidecar_close(NULL);
    fcs_cancel_free(NULL);
    puts("all well");
    return 0;
}
