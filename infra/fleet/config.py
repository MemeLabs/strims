#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Reads the operator's infra config ($STRIMS_INFRA_CONFIG, or
~/.strims/infra.yaml) for the fleet's scripts.

  config.py tofu-env             export lines for tofu.sh
  config.py cert-manager-secret  the relay zone's Route53 key, as cert-manager's Secret
  config.py fleetd-config ENV    fleetd's config as its Secret, from `tofu output -json`
                                 on stdin, fleet.ENV and the accounts
"""
import json
import os
import shlex
import sys
import urllib.parse
import urllib.request

import yaml

OVH = {"ovh-us": ("https://auth.us.ovhcloud.com/oauth2/token", "https://api.us.ovhcloud.com/1.0"),
       "ovh-ca": ("https://auth.ca.ovhcloud.com/oauth2/token", "https://api.ca.ovhcloud.com/1.0"),
       "ovh-eu": ("https://auth.eu.ovhcloud.com/oauth2/token", "https://api.eu.ovhcloud.com/1.0")}


def config_path():
    return os.environ.get("STRIMS_INFRA_CONFIG") or os.path.expanduser("~/.strims/infra.yaml")


def entry(c, section, name, driver, *keys):
    """The entry section.name, which must have driver and keys."""
    e = (c.get(section) or {}).get(name)
    if not isinstance(e, dict):
        sys.exit(f"{config_path()}: no {section}.{name}")
    if e.get("driver") != driver:
        sys.exit(f"{config_path()}: {section}.{name} has driver {e.get('driver')!r}, want {driver!r}")
    missing = [k for k in keys if not e.get(k)]
    if missing:
        sys.exit(f"{config_path()}: {section}.{name} has no {', '.join(missing)}")
    return e


def ovh_project(a):
    """The OVH account's one Public Cloud project."""
    token_url, api = OVH[a["endpoint"]]
    form = {"grant_type": "client_credentials", "client_id": a["client_id"], "client_secret": a["client_secret"], "scope": "all"}
    with urllib.request.urlopen(urllib.request.Request(token_url, data=urllib.parse.urlencode(form).encode()), timeout=30) as r:
        token = json.load(r)["access_token"]
    with urllib.request.urlopen(urllib.request.Request(api + "/cloud/project", headers={"Authorization": f"Bearer {token}"}), timeout=30) as r:
        (project,) = json.load(r)
    return project


def root_zone(c):
    return entry(c, "dns", "root_zone", "cloudflare", "zone", "zone_id", "api_token")


def tofu_env(c):
    root = root_zone(c)
    relay = entry(c, "dns", "relay_zone", "route53", "key", "secret")
    hetzner = entry(c, "cloud", "hetzner", "hetzner", "api_token")
    ovh_us = entry(c, "cloud", "ovh_us", "ovh", "endpoint", "client_id", "client_secret")
    out = {
        "HCLOUD_TOKEN": hetzner["api_token"],
        "CLOUDFLARE_API_TOKEN": root["api_token"],
        "AWS_ACCESS_KEY_ID": relay["key"],
        "AWS_SECRET_ACCESS_KEY": relay["secret"],
        "TF_VAR_ovh_us": json.dumps({**{k: ovh_us[k] for k in ("endpoint", "client_id", "client_secret")}, "project_id": ovh_project(ovh_us)}),
        "TF_VAR_zone": json.dumps({"id": root["zone_id"], "name": root["zone"], "no_mail": bool(root.get("no_mail"))}),
    }
    for k, v in out.items():
        print(f"export {k}={shlex.quote(v)}")


def cert_manager_secret(c):
    a = entry(c, "dns", "relay_zone", "route53", "key", "secret")
    print(json.dumps({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {"name": "route53-dns", "namespace": "cert-manager"},
        "type": "Opaque",
        "stringData": {"access-key-id": a["key"], "secret-access-key": a["secret"]},
    }))


def fleetd_config(c, env):
    out = {k: v["value"] for k, v in json.load(sys.stdin).items()}
    missing = [k for k in ("relay_zone", "relay_zone_id", "fleet_profile", "fleet_password", "relay_user_data", "operator_ssh_key") if k not in out]
    if missing:
        sys.exit(f"tofu has no {', '.join(missing)}: apply the fleet's tofu first")
    relay = entry(c, "dns", "relay_zone", "route53", "key", "secret")
    cfg = {
        "env": env,
        "zone": out["relay_zone"],
        "zone_id": out["relay_zone_id"],
        "profile": out["fleet_profile"],
        "password": out["fleet_password"],
        "boot": {
            "user_data": out["relay_user_data"],
            "ssh_keys": [out["operator_ssh_key"]],
            "labels": {"strims-role": "relay"},
        },
        **((c.get("fleet") or {}).get(env) or {}),
        "accounts": {**{k: c[k] for k in ("currency", "fx", "cloud") if k in c}, "dns": {"relay_zone": relay}},
    }
    print(json.dumps({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {"name": "fleetd", "namespace": "strims"},
        "type": "Opaque",
        "stringData": {"config.yaml": yaml.safe_dump(cfg, sort_keys=False)},
    }))


def main():
    cmds = {
        "tofu-env": (tofu_env, 0),
        "cert-manager-secret": (cert_manager_secret, 0),
        "fleetd-config": (fleetd_config, 1),
    }
    cmd, args = (sys.argv[1], sys.argv[2:]) if len(sys.argv) > 1 else (None, [])
    if cmd not in cmds or len(args) != cmds[cmd][1]:
        sys.exit(__doc__.rstrip())
    with open(config_path()) as f:
        cmds[cmd][0](yaml.safe_load(f) or {}, *args)


if __name__ == "__main__":
    main()
