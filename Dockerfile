FROM rust:1.99-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --locked --release

FROM gcr.io/distroless/cc-debian13:nonroot
LABEL org.opencontainers.image.source=https://github.com/thx-42/felis-relay
COPY --from=build /src/target/release/felis-relay /felis-relay
ENV FELIS_RELAY_LISTEN=0.0.0.0:8790
EXPOSE 8790
ENTRYPOINT ["/felis-relay"]
