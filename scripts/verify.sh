#!/usr/bin/env bash
# Vérification Cubelink : une seule commande, un tampon qui prouve qu'elle a réussi sur CET arbre.
# Usage : bash scripts/verify.sh --quick | --pr | --full | --quick-changed | --help
# Aucun test réel (host/tests Win32, E2E_REAL*) : ils ouvrent des fenêtres et exigent l'accord de l'utilisateur.
set -u

usage() {
  cat <<'EOF'
Usage : bash scripts/verify.sh <mode>

Portée : les crates Rust touchées ET celles qui en dépendent (scripts/rust-scope.mjs) ; le front seulement s'il a changé
(scripts/ci-plan.mjs). Tests Rust par cargo-nextest s'il est installé (comme la CI), sinon cargo test.

  --quick          Après une édition (fichiers modifiés depuis HEAD) : tsc et vitest si le front a changé ;
                   cargo check des crates de la portée.
  --pr             Avant la PR (fichiers modifiés depuis origin/canary) : cargo clippy --all-targets -D warnings
                   puis tests des crates de la portée ; tsc et vitest si le front a changé. La CI fait le reste
                   (workspace entier, Windows, E2E, cargo deny). Pas de rustfmt : une partie du dépôt n'est pas formatée.
  --full           Tout le dépôt : cargo fmt --all --check ; clippy et tests du workspace ; tsc ; vitest ;
                   cargo deny check (s'il est installé). Rarement utile : c'est le travail de la CI.
  --quick-changed  Hook Stop : avertit seulement (code 0 toujours), comme --quick sans vitest.
  --help           Cette aide.

Tampon : $(git rev-parse --git-path cubelink-verify.stamp), écrit seulement si tout est vert.
Signature : sha256 de HEAD, `git status --porcelain`, `git diff HEAD`, `git diff --cached` et du contenu des fichiers
non suivis.
Un tampon full satisfait --pr et --quick ; un tampon pr satisfait --quick.
EOF
}

mode=${1:-}
case "$mode" in
  --quick|--pr|--full|--quick-changed) ;;
  --help|-h) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac

# --- Hook Stop : stop_hook_active d'abord, avertissement seulement ---------------------------------------
if [ "$mode" = "--quick-changed" ]; then
  input=""
  if [ ! -t 0 ]; then input=$(timeout 2 cat 2>/dev/null || true); fi
  if grep -Eq '"stop_hook_active"[[:space:]]*:[[:space:]]*true' <<<"$input"; then
    exit 0
  fi
fi

root=$(git rev-parse --show-toplevel 2>/dev/null) || { echo "Pas dans un dépôt git." >&2; [ "$mode" = "--quick-changed" ] && exit 0; exit 2; }
cd "$root" || exit 2

# --- Portée ------------------------------------------------------------------------------------------------
# Fichiers modifiés : depuis HEAD (arbre de travail et non suivis) ; en --pr, aussi les commits depuis origin/canary.
changed_files() {
  {
    git diff HEAD --name-only
    git ls-files --others --exclude-standard
    if [ "$mode" = "--pr" ] && base=$(git merge-base HEAD origin/canary 2>/dev/null); then
      git diff --name-only "$base" HEAD
    fi
  } 2>/dev/null | sort -u
}

# Une portée illisible n'est jamais « rien à vérifier » : erreur (le hook Stop, lui, se tait).
scope_error() {
  [ "$mode" = "--quick-changed" ] && exit 0
  echo "ÉCHEC : $1. Tampon non écrit." >&2
  exit 2
}

if [ "$mode" = "--pr" ]; then
  git rev-parse --verify -q origin/canary >/dev/null || scope_error "origin/canary introuvable (git fetch)"
fi
changed=$(changed_files)
crates=""
front=false
if [ -n "$changed" ]; then
  crates=$(node scripts/rust-scope.mjs <<<"$changed") || scope_error "scripts/rust-scope.mjs (cargo metadata) a échoué"
  plan=$(node scripts/ci-plan.mjs <<<"$changed") || scope_error "scripts/ci-plan.mjs a échoué"
  grep -q '^front=true$' <<<"$plan" && front=true
fi
pkg_args=()
for c in $crates; do pkg_args+=(-p "$c"); done

if [ "$mode" = "--quick-changed" ]; then
  # Avertissements seulement : jamais de blocage, jamais de test, de clippy ni de vitest.
  if [ "$front" = true ]; then
    out=$(npx tsc --noEmit 2>&1) \
      || { echo "AVERTISSEMENT (verify.sh --quick-changed) : npx tsc --noEmit a échoué :" >&2; head -n 15 <<<"$out" >&2; }
  fi
  if [ ${#pkg_args[@]} -gt 0 ]; then
    out=$(cargo check "${pkg_args[@]}" 2>&1) \
      || { echo "AVERTISSEMENT (verify.sh --quick-changed) : cargo check ${pkg_args[*]} a échoué :" >&2; tail -n 15 <<<"$out" >&2; }
  fi
  exit 0
fi

# --- Tampon ------------------------------------------------------------------------------------------------
stamp=$(git rev-parse --git-path cubelink-verify.stamp)

signature() {
  {
    echo "HEAD"; git rev-parse HEAD
    echo "STATUS"; git status --porcelain
    echo "DIFF-HEAD"; git diff HEAD
    echo "DIFF-CACHED"; git diff --cached
    echo "UNTRACKED"; git ls-files -z --others --exclude-standard | xargs -0 -r sha256sum
  } | sha256sum | cut -d' ' -f1
}

# Rang d'un mode : un tampon de rang supérieur ou égal satisfait la demande.
rank() { case "$1" in full) echo 3 ;; pr) echo 2 ;; quick) echo 1 ;; *) echo 0 ;; esac; }

sig_start=$(signature)
want=${mode#--}
if [ -f "$stamp" ]; then
  st_mode=$(sed -n 's/^mode=//p' "$stamp")
  st_sig=$(sed -n 's/^sig=//p' "$stamp")
  if [ "$st_sig" = "$sig_start" ] && [ "$(rank "$st_mode")" -ge "$(rank "$want")" ]; then
    echo "déjà vert pour cet arbre (tampon $st_mode, signature ${sig_start:0:12})"
    exit 0
  fi
fi

# --- Exécution ---------------------------------------------------------------------------------------------
ran=()
run() {
  echo
  echo "\$ $*"
  "$@"
  local rc=$?
  if [ $rc -ne 0 ]; then
    echo "ÉCHEC (code $rc) : $*"
    echo "Tampon non écrit."
    exit $rc
  fi
  echo "OK : $*"
  ran+=("$*")
}

has_nextest() { cargo nextest --version >/dev/null 2>&1; }

rust_tests() {
  if has_nextest; then run cargo nextest run "$@"; else run cargo test "$@"; fi
}

# vitest sur la moitié des cœurs : la machine sert aussi à d'autres agents, et sous forte charge les tests jsdom à délais
# réels dépassent leurs attentes (mesuré : 1 échec sur 3 avec tous les cœurs, 0 sur 3 avec 4 workers, charge ~25).
front_checks() {
  run npx tsc --noEmit
  run npx vitest run --maxWorkers=50%
}

scope=${crates//$'\n'/ }
echo "Portée Rust : ${scope:-aucune crate} ; front : $front"
case "$mode" in
  --full)
    front_checks
    run cargo fmt --all --check
    run cargo clippy --workspace --all-targets -- -D warnings
    rust_tests --workspace
    if command -v cargo-deny >/dev/null 2>&1; then run cargo deny check; else echo "cargo-deny absent : vérifié par la CI seulement"; fi
    ;;
  --pr)
    # Le front d'abord : rapide, et ses tests (jsdom, délais réels) supportent mal une machine chauffée par nextest.
    [ "$front" = true ] && front_checks
    if [ ${#pkg_args[@]} -gt 0 ]; then
      run cargo clippy "${pkg_args[@]}" --all-targets -- -D warnings
      rust_tests "${pkg_args[@]}"
    fi
    ;;
  --quick)
    [ "$front" = true ] && front_checks
    [ ${#pkg_args[@]} -gt 0 ] && run cargo check "${pkg_args[@]}"
    ;;
esac
[ ${#ran[@]} -eq 0 ] && echo "Rien à vérifier pour ces fichiers."

# L'arbre ne doit pas avoir bougé pendant la vérification (sinon le vert ne vaut pas pour l'arbre final).
sig_end=$(signature)
if [ "$sig_end" != "$sig_start" ]; then
  echo
  echo "L'arbre a changé pendant la vérification : tampon non écrit, relancer."
  exit 1
fi

tmp="$stamp.tmp.$$"
{
  echo "mode=$want"
  echo "sig=$sig_end"
  echo "date=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "head=$(git rev-parse HEAD)"
} >"$tmp" && mv "$tmp" "$stamp"

echo
echo "VERT ($want) : ${#ran[@]} commande(s) exécutée(s)."
echo "Tampon écrit : $stamp (mode=$want, signature ${sig_end:0:12})"
exit 0
