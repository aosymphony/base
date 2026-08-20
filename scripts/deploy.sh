#!/usr/bin/env bash
# THE entry point for this family's deployment AND for regenerating the
# derived artifacts a deployment installs.
#
#   deploy.sh <install|uninstall|verify> <category> [component…]
#   deploy.sh generate <man|specs-cli|docs|all>
#   deploy.sh --list                 the categories THIS family ships
#   deploy.sh generate --list        the artifacts THIS repo can generate
#
# Both a verb and a category are required — there is no default for
# either. Categories are discovered from specs/deploy/<category>/, so this
# file is identical in every repo and a family that ships no systemd units
# simply has no systemd category.
#
# `generate` runs BEFORE `install`: it produces the man pages and cli.yaml
# that `install host man` copies out. It works in repos with nothing to
# deploy at all — a library still has docs to build.
#
# Thin delegator — the shared fleet driver in ao/deploy does the work.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export AO_REPO_ROOT="$here/.."
exec "${AO_DEPLOY_SCRIPTS:-$here/../../ao/deploy}/deploy.sh" "$@"
