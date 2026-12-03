Small baseline/progressive JPEGs for the scan walker tests in `src/images/decode.rs`
(each < 1 KB). Made with libjpeg-turbo 3.2.0 `cjpeg` from deterministic noisy-gradient
PPMs (`src_17x9.ppm`, `src_33x17.ppm`: seeded Python `random`, not committed):

- `s420_17x9.jpg`: `cjpeg -quality 85 -sample 2x2 src_17x9.ppm`
- `s422_33x17.jpg`: `cjpeg -quality 85 -sample 2x1 src_33x17.ppm`
- `s440_17x9.jpg`: `cjpeg -quality 85 -sample 1x2 src_17x9.ppm`
- `s411_33x17.jpg`: `cjpeg -quality 85 -sample 4x1 src_33x17.ppm`
- `restart_1b_33x17.jpg`: `cjpeg -quality 85 -sample 2x2 -restart 1B src_33x17.ppm`
- `restart_3_33x17.jpg`: `cjpeg -quality 85 -sample 1x1 -restart 3 src_33x17.ppm`
- `optimize_33x17.jpg`: `cjpeg -quality 85 -sample 2x2 -optimize src_33x17.ppm`
- `noninterleaved_33x17.jpg`: `cjpeg -quality 85 -sample 2x2 -scans noninterleaved.scans src_33x17.ppm`,
  where `noninterleaved.scans` is `0: 0 63 0 0;` `1: 0 63 0 0;` `2: 0 63 0 0;` (one line each)
- `gray_17x9.jpg`: `cjpeg -quality 85 -grayscale src_17x9.ppm`
- `progressive_33x17.jpg`: `cjpeg -quality 85 -progressive src_33x17.ppm`
