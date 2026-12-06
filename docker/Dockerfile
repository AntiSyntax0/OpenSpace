# Runtime image for the OpenSpace server. The release workflow copies prebuilt
# static (musl) binaries into docker/bin/<arch>/ before building.
# To build from source instead, use docker/Dockerfile.source.
FROM alpine:3.20
ARG TARGETARCH
RUN addgroup -S openspace && adduser -S -G openspace -h /data openspace \
 && apk add --no-cache ca-certificates tini
COPY docker/bin/${TARGETARCH}/openspace-server /usr/local/bin/openspace-server
COPY content /usr/share/openspace/content
USER openspace
WORKDIR /data
VOLUME ["/data"]
EXPOSE 7878
ENV OPENSPACE_CONFIG=/data/server.toml
ENTRYPOINT ["/sbin/tini", "--", "/bin/sh", "-c", "test -f \"$OPENSPACE_CONFIG\" || openspace-server init-config \"$OPENSPACE_CONFIG\"; exec openspace-server --config \"$OPENSPACE_CONFIG\""]
