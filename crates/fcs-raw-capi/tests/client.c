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
    FILE *f = fopen(args[1], "rb");
    CHECK(f);
    fseek(f, 0, SEEK_END);
    size_t len = (size_t)ftell(f);
    rewind(f);
    uint8_t *bytes = malloc(len);
    CHECK(fread(bytes, 1, len, f) == len);
    fclose(f);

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
    /* The library keeps nothing of what it was lent. */
    memset(bytes, 0, len);
    free(bytes);

    /* The same samples as Rust has, at each depth, whole and in part. */
    size_t w, h, channels;
    CHECK(fcs_size(editor, TEXT(RECIPE), 0, &w, &h, NULL) == 0 && w == 301 && h == 200);
    char found[256];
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
    sprintf(found + at, "%016llx", (unsigned long long)hashed(out));
    fcs_free(out);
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

    /* Several threads at one editor. */
    pthread_t threads[4];
    uint64_t hashes[4] = {0};
    for (int i = 0; i < 4; i++) CHECK(pthread_create(&threads[i], NULL, renders, &hashes[i]) == 0);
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

    fcs_close(NULL);
    fcs_sidecar_close(NULL);
    fcs_cancel_free(NULL);
    puts("all well");
    return 0;
}
