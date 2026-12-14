# The fleet controller's image: fleetd and the pinned HiGHS solver it runs
# (hack/highs/install.sh), both static, built on the host by push.sh.
FROM ubuntu:26.04
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY fleetd highs /usr/local/bin/
ENV HIGHS=/usr/local/bin/highs
ENTRYPOINT ["/usr/local/bin/fleetd"]
