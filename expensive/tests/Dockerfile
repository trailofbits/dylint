FROM alpine

COPY . dylint

WORKDIR dylint

RUN apk --no-cache add g++ pkgconfig openssl-dev openssl-libs-static

# smoelius: Based on: https://www.rust-lang.org/learn/get-started
RUN wget -O - https://sh.rustup.rs | sh -s -- -y

ENV PATH="/root/.cargo/bin:$PATH"

# smoelius: The nightly toolchain is needed by the `can_install_while_driver_is_running` test.
RUN rustup install nightly
RUN rustup component add llvm-tools-preview rustc-dev --toolchain nightly

RUN cargo install cargo-nested
RUN cargo install --path dylint-link

RUN cargo nested fetch

# The example libraries are `cdylib`s, which require a dynamic CRT on musl. `nested_workspace`
# clears `CARGO_ENCODED_RUSTFLAGS` before building the example libraries, but preserves
# `CARGO_BUILD_RUSTFLAGS`.
RUN CARGO_BUILD_RUSTFLAGS="-C target-feature=-crt-static" cargo build --all-targets

# Driver binaries link to rustc's dynamic libraries, so their builds also need a dynamic CRT.
# `driver_builder` forwards `RUSTFLAGS` to each driver build.
RUN RUSTFLAGS="-C target-feature=-crt-static" cargo test -p dylint --lib
