FROM debian:trixie-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && install -d /usr/share/postgresql-common/pgdg /etc/postgresql-common \
    && curl --fail --silent --show-error --location \
        https://www.postgresql.org/media/keys/ACCC4CF8.asc \
        --output /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc \
    && printf '%s\n' \
        'Types: deb' \
        'URIs: https://apt.postgresql.org/pub/repos/apt' \
        'Suites: trixie-pgdg' \
        'Components: main' \
        'Signed-By: /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc' \
        >/etc/apt/sources.list.d/pgdg.sources \
    && printf '%s\n' 'create_main_cluster = false' >/etc/postgresql-common/createcluster.conf \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
        postgresql-19 postgresql-19-auto-failover pg-auto-failover-cli \
    && install -d -o postgres -g postgres /var/lib/refract-ha \
    && rm -rf /var/lib/apt/lists/*

ENV HOME=/var/lib/refract-ha \
    PATH=/usr/lib/postgresql/19/bin:$PATH \
    XDG_CONFIG_HOME=/var/lib/refract-ha/config \
    XDG_DATA_HOME=/var/lib/refract-ha/data \
    XDG_RUNTIME_DIR=/var/lib/refract-ha/run \
    PGDATA=/var/lib/refract-ha/pgdata
USER postgres
WORKDIR /var/lib/refract-ha
STOPSIGNAL SIGTERM
ENTRYPOINT ["pg_autoctl"]
