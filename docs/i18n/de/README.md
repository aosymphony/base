---
translated_from: {source: ../README.md, sha256: 7e21ea1dbfe18b0bc343663b1efc92de07d5dd8a397e77fc73bc689123e69041, lang: de}
---

# base — das AO-Laufzeit-Substrat (der Boden)

**Stellt die gemeinsame Laufzeit-Infrastruktur bereit, gegen die jedes AO-Produkt-Binary linkt.** Vier kleine Bibliotheks-Crates liefern die übergreifende Mechanik, die eine Produkt-CLI braucht — Kommando-Verschachtelung im Stil von kubectl und strukturierte Fehler (`cli-common`), eine einheitliche konfigurierbare Persistenzschicht (`persistence`), Auflösung von Profilen und Secrets (`profile`) und die Fähigkeits-Registry für Hersteller/Engine/Variante (`registry`). Dies ist einer der beiden Böden des AO-Polyrepos (der andere ist `ao-pkgm`). Der Dach-**Executor** `aoex`, der vor den Produkten steht, liegt in einem eigenen Repo, **`ao-aoex`**; `ao-base` ist eine reine Bibliothek.

> **Substrat · eingebettet** · Oberflächen: **Bibliothek**

## Oberflächen

- **Bibliothek** — Abhängigkeit von den `base-*`-Crates: `base-cli-common`, `base-persistence`, `base-profile`, `base-registry`. Sie sind das Substrat, auf dem jede Produkt-CLI und jeder Dienst aufbaut. Der vollständige Stack steht unter [Layout](#layout). (Der Executor `aoex`, der `base-cli-common` nutzt, liegt in [`ao-aoex`](../aoex).)

## Layout

```
ao-base/
├── cli-common/    base-cli-common — kubectl-style nesting, --elapsed,
│                   agent-mode plumbing, structured errors, examples
├── persistence/   base-persistence — PersistenceMode + Backend, the
│                   per-package per-mode default factory
├── profile/       base-profile — $AO_HOME/config/profiles.yaml,
│                   $AO_PROFILE resolution, indirect secret resolution
├── registry/      base-registry — per-deployment vendor/engine/variant
│                   catalogue + per-entry capability flags
├── scripts/       deploy.sh generate — man pages, cli.yaml, API docs
├── Makefile       build / test / doc / fmt / clippy
└── Cargo.toml     workspace
```

Das Layout folgt [`../ao/LAYOUT-conventions.md`](../ao/LAYOUT-conventions.md) (eine Bibliothek: kein `cli/`, kein `deploy/`, keine Man-Pages).

| Crate | Rolle |
|---|---|
| `base-cli-common` | gemeinsame CLI-Hilfen: Kommando-Verschachtelung, Zeitmessung, Agent-Modus, Fehler |
| `base-persistence` | einheitliche konfigurierbare Persistenz (Modus + Backend + Standardwerte) |
| `base-profile` | profilbasierte Konfiguration + indirekte Auflösung von Secrets |
| `base-registry` | Registry für Hersteller/Engine/Variante + Fähigkeits-Flags |

Die Domänenschicht `fndn/` + `walkers/` liegt in **fndn**, die Migrations-IR-Familie in **irpr** und das Vokabular pro Produkt in **onto**; das PKGM-Archivformat liegt in **pkgm** (dem anderen Boden). `ao-base` ist ausschließlich das Laufzeit-Substrat.

## Abhängigkeiten / Abhängige

Dieses Repo (ein Bibliotheks-Repo — keine Familien-CLI) liegt in zwei Abhängigkeitsgraphen. Kantenkonvention in beiden: Eine Kante zeigt von der Abhängigkeit zum Abhängigen, Abhängigkeiten sind also eingehende Nachbarn und Abhängige ausgehende Nachbarn.

**Der Rust-Graph** — Repos (Familien), die die Crates der anderen per Git-Tag importieren:

- **rust-dependencies:** nichts repoübergreifend — `ao-base` ist ein L0-Boden des AO-Polyrepos; jede Crate hängt nur von benachbarten `base-*`-Crates und von crates.io ab.
- **rust-dependents:** der Familien-Executor `ao-aoex` (für `base-cli-common`), `ao-pkgm` (das Paketformat, der andere Boden) und die Produkte, die ihre CLIs auf dem Substrat bauen — `ao-wfen`, `ao-mftr`, `ao-obsv`, `ao-micv`, `ao-trfm`, `ao-emit`, `ao-extr`, `ao-disc`, `ao-prot`, `ao-migr`.

Nicht Teil des Workflow-Graphen — ein Bibliotheks-Repo ist nur über den Rust-Graphen eingebunden.

## Build / Test

```sh
cargo build --workspace
cargo test  --workspace
```

## Polyrepo-Integration

WIE der Rust-Graph oben mechanisch verdrahtet ist: `ao-base` selbst hat **keine repoübergreifenden Abhängigkeiten** — es ist ein Polyrepo-Boden (siehe `../ao/REPOSITORY-MODEL.md`). Nachgelagerte Repos hängen per Git-Tag aus `github.com/bs2910/ao-*` davon ab, sodass ein frischer eigenständiger Klon baut, indem er seine Geschwister holt; für die lokale gemeinsame Entwicklung lenkt eine per gitignore ausgeschlossene `[patch]`-Überschreibung in `.cargo/config.toml` (erzeugt von `ao/scripts/build/cohort-convert-to-patch.py`) diese Abhängigkeiten auf die Arbeitskopien der Geschwister um. Jedes Repo wird mit `ao/fleet/build-all.sh` gebaut und getestet. Jede Crate erbt `version` / `edition` / `rust-version` / `license` / `authors` von `[workspace.package]` in der Wurzel-`Cargo.toml`.

## Diagramme

- Jedes Bild unten wird von `aoex diag` aus einer Quelle erzeugt, die AO hält — nie von Hand gezeichnet; `aoex diag export --docs` auf dieser Seite zeichnet sie neu, und die Flotten-Gate-Prüfung check-doc-diagrams schlägt bei einem veralteten Bild fehl.
- Die Begriffe: Ein DAG (gerichteter azyklischer Graph) hat Pfeile in eine Richtung und keinen Pfad, der zurückkommt — eine Karte, eine Build-Reihenfolge, eine Kette; ein DG (gerichteter Graph) darf einen haben — die Bedarfe der Familien, ein Netzwerk, ein Zustandsautomat.

- Als UML-Komponente: was sie nutzt, wer sie nutzt, die Daemons, die sie ausliefert.

<!-- diag:view uml_component_base -->
![UML: base — Komponenten](docs/diagrams/types/uml_component_base.svg)
