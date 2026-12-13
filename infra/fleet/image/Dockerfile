# The relay image: strims-svc, built on the host (hence the matching Ubuntu
# release), with iproute2 for relay.sh.
FROM ubuntu:26.04
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates iproute2 \
 && rm -rf /var/lib/apt/lists/*
COPY strims-svc relay.sh /usr/local/bin/
ENTRYPOINT ["/usr/local/bin/relay.sh"]
