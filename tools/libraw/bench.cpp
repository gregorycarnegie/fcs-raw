// LibRaw's half of the README's comparison: times it on files already in memory. LibRaw is
// not part of fcs-raw; build this against its release (0.22.3 was used), and with /openmp
// from its source for the threaded build:
//   cl /O2 /EHsc /std:c++17 /MD /I<LibRaw> bench.cpp /link /LIBPATH:<LibRaw>\lib libraw.lib
//
// Usage: bench <runs> <quality, or -1 to decode only> <list of paths, one a line>
// Prints a JSON line a file: the best and median ms to decode (open_buffer and unpack) and to
// develop (dcraw_process and make_mem_image). Making and freeing LibRaw are left out, as they
// are for fcs-raw in examples/bench.rs. Automatic brightness and rotation are off: fcs-raw
// does neither.
#include <libraw/libraw.h>
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <memory>
#include <string>
#include <vector>

using Clock = std::chrono::steady_clock;
static double since(Clock::time_point t) {
    return std::chrono::duration<double, std::milli>(Clock::now() - t).count();
}
static double best(const std::vector<double>& v) { return v.empty() ? -1 : *std::min_element(v.begin(), v.end()); }
static double median(std::vector<double> v) {
    if (v.empty()) return -1;
    std::sort(v.begin(), v.end());
    return v[v.size() / 2];
}

int main(int argc, char** argv) {
    if (argc != 4) return 2;
    const int runs = atoi(argv[1]), quality = atoi(argv[2]);
    std::ifstream list(argv[3]);
    std::string line;
    int index = 0;
    while (std::getline(list, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        std::ifstream f(std::filesystem::u8path(line), std::ios::binary);
        std::vector<char> bytes((std::istreambuf_iterator<char>(f)), {});
        std::vector<double> dec, dev;
        int err = bytes.empty() ? -1 : 0, w = 0, h = 0, ow = 0, oh = 0, warn = 0;
        std::unique_ptr<LibRaw> lr;
        for (int i = 0; i < runs && !err; i++) {
            lr = std::make_unique<LibRaw>();
            auto t = Clock::now();
            err = lr->open_buffer(bytes.data(), bytes.size());
            if (!err) err = lr->unpack();
            dec.push_back(since(t));
            w = lr->imgdata.sizes.raw_width;
            h = lr->imgdata.sizes.raw_height;
        }
        if (!err && quality >= 0) {
            auto& p = lr->imgdata.params;
            p.use_camera_wb = 1;
            p.no_auto_bright = 1;
            p.user_flip = 0;
            p.output_bps = 8;
            p.output_color = 1;
            p.user_qual = quality;
            for (int i = 0; i < runs && !err; i++) {
                auto t = Clock::now();
                err = lr->dcraw_process();
                libraw_processed_image_t* im = err ? nullptr : lr->dcraw_make_mem_image(&err);
                dev.push_back(since(t));
                if (im) { ow = im->width; oh = im->height; LibRaw::dcraw_clear_mem(im); }
            }
        }
        if (lr) warn = (int)lr->imgdata.process_warnings;
        printf("{\"i\":%d,\"err\":%d,\"w\":%d,\"h\":%d,\"ow\":%d,\"oh\":%d,\"warn\":%d,\"dec\":%.2f,\"dec_med\":%.2f,\"dev\":%.2f,\"dev_med\":%.2f}\n",
               index++, err, w, h, ow, oh, warn, best(dec), median(dec), best(dev), median(dev));
        fflush(stdout);
    }
}
