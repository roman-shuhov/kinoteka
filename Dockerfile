# Build
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
# The commit this image is built from, for Settings to show: an image build has no .git to ask.
ARG KINOTEKA_COMMIT=""
# Where this build looks for its own updates: owner/repository on GitHub.
ARG KINOTEKA_UPDATE_REPO=""
# Optional: a TMDB key of your own to ship inside this build, so the Fetch
# button works without anyone typing a key. It becomes part of the program and
# can be read out of it by anyone who has the image, so use a key made for
# this purpose. A key typed into Settings always takes its place. To give a
# key to one server only, set KINOTEKA_TMDB_KEY when you run it instead.
ARG KINOTEKA_BUILD_TMDB_KEY=""
ENV KINOTEKA_UPDATE_REPO=${KINOTEKA_UPDATE_REPO} KINOTEKA_BUILD_TMDB_KEY=${KINOTEKA_BUILD_TMDB_KEY} KINOTEKA_COMMIT=${KINOTEKA_COMMIT}
RUN cargo build --release --locked

# Optional helpers for pulling trailers and theme music, both from GitHub:
# yt-dlp, and Deno, the JavaScript runtime yt-dlp needs for YouTube.
# Rebuild the image now and then to refresh them; YouTube changes often.
FROM debian:bookworm-slim AS tools
ARG TARGETARCH
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl unzip \
 && case "${TARGETARCH:-amd64}" in arm64) arch=aarch64 ;; *) arch=x86_64 ;; esac \
 && mkdir /out \
 && curl -fsSL -o /tmp/deno.zip "https://github.com/denoland/deno/releases/latest/download/deno-${arch}-unknown-linux-gnu.zip" \
 && unzip /tmp/deno.zip -d /out \
 && curl -fsSL -o /out/yt-dlp "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp" \
 && chmod 755 /out/deno /out/yt-dlp

# Run
FROM debian:bookworm-slim
# python3 runs plugins and yt-dlp.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg ca-certificates python3 intel-media-va-driver mesa-va-drivers \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --gid 1000 kinoteka \
 && useradd --uid 1000 --gid 1000 --home-dir /data --no-create-home --shell /usr/sbin/nologin kinoteka \
 && mkdir /data && chown 1000:1000 /data
COPY --from=build /src/target/release/kinoteka /usr/local/bin/kinoteka
COPY --from=tools /out/deno /out/yt-dlp /usr/local/bin/
# No USER line, on purpose. The server starts as root only to make sure it
# can write to /data, then gives up root for good: it runs as whoever owns
# that folder, and a folder that is new or still root's (a bind mount Docker
# has just created) is first handed to KINOTEKA_RUN_AS. So nobody has to
# prepare a data folder or match user ids by hand. Started with --user, the
# server simply runs as that user.
# A container is replaced, not patched: updates are reported but never installed in place.
ENV KINOTEKA_DATA=/data KINOTEKA_RUN_AS=1000:1000 KINOTEKA_NO_SELF_UPDATE=1
VOLUME /data
EXPOSE 8321
ENTRYPOINT ["kinoteka"]
