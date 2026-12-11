# The relay image: strims-svc, built on the host (hence the matching Ubuntu
# release), with ffmpeg for the test-pattern ingest.
FROM ubuntu:26.04
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates jq ffmpeg \
 && rm -rf /var/lib/apt/lists/*
COPY strims-svc relay.sh ingest.sh /usr/local/bin/
ENTRYPOINT ["/usr/local/bin/relay.sh"]
