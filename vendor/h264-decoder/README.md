# The H.264 decoder of video calls

`src` here and in `../h264-common` is that of `rusty_h264-decoder` and
`rusty_h264-common` 1.0.0 on crates.io (commit `1561cf1be16e` of
[rusty_h264](https://github.com/remade-with-rust/rusty_h264)), not changed in a
single line. BSD-2-Clause, see `LICENSE`.

Why a copy (ADR-107): the decoder reads bytes a contact sent. The encoder needs
the SIMD of `rusty_h264-accel`, which is `unsafe`, and turns it on in
`rusty_h264-common`. Cargo builds one `rusty_h264-common` for a program, so the
decoder would run that `unsafe` too. These packages have names of their own, and
their features are gone:

- no `asm`: `rusty_h264-accel` cannot be turned on;
- no `std`: the decoder reads no environment variables, starts no threads and
  prints nothing.

Both crates forbid `unsafe`. `wide` and `bytemuck` below them do not.

An update: copy `src` of both again and compare with `diff -r`.
