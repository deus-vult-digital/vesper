# The Vesper Hub, from the programs in a release. The build context is an unpacked release tarball.
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
LABEL org.opencontainers.image.source="https://github.com/deus-vult-digital/vesper" \
      org.opencontainers.image.description="The Vesper Hub: family screen time, at home" \
      org.opencontainers.image.licenses="MIT"
RUN apt-get update -qq \
 && apt-get upgrade -y -qq >/dev/null \
 && apt-get install -y -qq --no-install-recommends ca-certificates curl iproute2 tzdata >/dev/null \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -m 0700 /var/lib/vesper \
 # vesperd looks for this file, and then leaves updates to Docker.
 && install -D /dev/null /usr/share/vesper/docker-image
COPY bin/vesperd bin/vesperctl /usr/local/bin/
HEALTHCHECK --interval=15s --start-period=60s --start-interval=1s CMD ["vesperctl", "--local", "setup", "status"]
ENTRYPOINT ["vesperd", "--headless", "--sync-role", "hub"]
