---
translated_from: {source: ../README.md, sha256: 164af3c044e9d5d62d63376cb6f7ab96e57eabd1e88865cfa4629d1e97c07d36, lang: de}
---

# base — das AO-Laufzeit-Substrat (der Boden)

**Stellt die gemeinsame Laufzeit-Infrastruktur bereit, gegen die jedes AO-Produkt-Binary linkt.** Elf Bibliotheks-Crates liefern die übergreifende Mechanik, die eine Produkt-CLI braucht: Kommando-Verschachtelung im Stil von kubectl und strukturierte Fehler (`cli-common`), Profile mit geschichteter Konfiguration und indirekten Secrets (`profile`), das Vokabular der Persistenz (`persistence`), die Fähigkeits-Registry für Hersteller/Engine/Variante (`registry`), die Kennungen der Flotte (`ids`), Adressierung nach Inhalt (`content`) und die Speicherschicht — Orte und S3-Dialektprofile (`stor`), Dateisystem-Arten (`stor-ioc`), der Trait `Storage` mit seinen Backends POSIX, S3, Azure Blob, GCS und Arbeitsspeicher (`stor-read`), Aufbewahrung (`stor-retention`) und Band (`stor-tape`). Dies ist einer der beiden Böden des AO-Polyrepos (der andere ist `ao-pkgm`). Der Dach-**Executor** `aoex`, der vor den Produkten steht, liegt in einem eigenen Repo, **`ao-aoex`**; `ao-base` ist eine reine Bibliothek.

> **Substrat · eingebettet** · Oberflächen: **Bibliothek**

## Oberflächen

- **Bibliothek** — Abhängigkeit von den `base-*`-Crates (und `stor-ioc`), aufgeführt unter [Layout](#layout). Sie sind das Substrat, auf dem jede Produkt-CLI und jeder Dienst aufbaut. (Der Executor `aoex`, der `base-cli-common` nutzt, liegt in [`ao-aoex`](../aoex).)

## Layout

```
ao-base/
├── lib/cli-common/      base-cli-common — kubectl-style nesting, --elapsed,
│                         agent mode, machine-readable help, deep links,
│                         registry arguments, structured errors
├── lib/content/         base-content — content keys (BLAKE3, SHA-2),
│                         sharded content paths, binary delta codec
├── lib/ids/             base-ids — PackageId, ContainerId, RunId, … as names
├── lib/persistence/     base-persistence — PersistenceMode, BackendKind,
│                         PersistenceConfig, the BackendFactory trait
├── lib/profile/         base-profile — profiles.yaml, active profile,
│                         layered fields with provenance, secrets by
│                         reference (env, OS keyring, OpenBao)
├── lib/registry/        base-registry — per-deployment vendor/engine/variant
│                         catalogue + capability flags
├── lib/stor/            base-stor — StorageLocator, archive layout,
│                         S3 dialect profiles
├── lib/stor-ioc/        stor-ioc — filesystem flavors, I/O strategy hints
├── lib/stor-read/       base-stor-read — the Storage trait (byte buffers,
│                         streams, async front), POSIX, S3, Azure Blob, GCS,
│                         in-memory; the factory from a persistence value or
│                         URL; envelope encryption and S3 SSE; the
│                         observation layer (spans, Prometheus metrics)
├── lib/stor-retention/  base-stor-retention — retention policy re-exports
├── lib/stor-tape/       base-stor-tape — LTFS volumes with an mtx changer,
│                         raw st(4) tape with libraries, pools and a catalog,
│                         LTO hardware encryption keys
├── scripts/             live-run.sh — recorded runs against real stores
├── Makefile             build / test / doc / fmt / clippy
└── Cargo.toml           workspace
```

Das Layout folgt [`../ao/LAYOUT-conventions.md`](../ao/LAYOUT-conventions.md) (eine Bibliothek: kein `cli/`, kein `deploy/`, keine Man-Pages).

| Crate | Rolle |
|---|---|
| `base-cli-common` | gemeinsame CLI-Hilfen: Kommando-Verschachtelung, Zeitmessung, Agent-Modus, maschinenlesbare Hilfe, Deep Links, Fehler |
| `base-content` | Inhaltsschlüssel mit wählbarem Hash, verteilte Inhaltspfade, binärer Delta-Codec |
| `base-ids` | die Kennungen der Flotte als reine Namen |
| `base-persistence` | das Vokabular der Persistenz: Betriebsmodus, Backend-Art, Konfiguration, Factory-Trait |
| `base-profile` | Profile, geschichtete Konfiguration je Feld mit Herkunft, Secrets per Referenz (Umgebung, Schlüsselbund des Betriebssystems, OpenBao) |
| `base-registry` | Registry für Hersteller/Engine/Variante + Fähigkeits-Flags |
| `base-stor` | wo ein Bestand liegt (POSIX oder Objektspeicher), Archivaufbau, S3-Dialektprofile |
| `stor-ioc` | Typen für Dateisystem-Art und I/O-Strategie |
| `base-stor-read` | der Trait `Storage` und seine Backends (POSIX, S3, Azure Blob, GCS, Arbeitsspeicher), gestreamte und asynchrone Ein-/Ausgabe, die Factory, Verschlüsselung im Ruhezustand, Metriken und Tracing |
| `base-stor-retention` | Aufbewahrungsregeln über dem Speichersubstrat |
| `base-stor-tape` | Band: LTFS mit einem Wechsler, rohes `st(4)` mit Bibliotheken, Pools und einem Katalog, LTO-Hardwareschlüssel |

Die Domänenschicht `fndn/` + `walkers/` liegt in **fndn**, die Migrations-IR-Familie in **irpr** und das Vokabular pro Produkt in **onto**; das PKGM-Archivformat liegt in **pkgm** (dem anderen Boden). `ao-base` ist ausschließlich das Laufzeit-Substrat.

## Abhängigkeiten / Abhängige

Dieses Repo (ein Bibliotheks-Repo — keine Familien-CLI) liegt in zwei Abhängigkeitsgraphen. Kantenkonvention in beiden: Eine Kante zeigt von der Abhängigkeit zum Abhängigen, Abhängigkeiten sind also eingehende Nachbarn und Abhängige ausgehende Nachbarn.

**Der Rust-Graph** — Repos (Familien), die die Crates der anderen per Git-Tag importieren:

- **rust-dependencies:** `fndn`, nur seine offenen Blatt-Crates (`fndn-prim`: Orte, Secret-Referenzen, SigV4; `fndn-source-access`), und `msgh` (`msgh-lib`, die nummerierten Meldungen); sonst hängt jede Crate nur von benachbarten `base-*`-Crates und von crates.io ab.
- **rust-dependents:** der Familien-Executor `ao-aoex` (für `base-cli-common`), `ao-pkgm` (das Paketformat, der andere Boden) und die Familien, die auf dem Substrat bauen — `wfen`, `mftr`, `obsv`, `micv`, `trfm`, `emit`, `extr`, `crwl`, `disc`, `prot`, `migr`, `pkct`, `pkcm`, `guip`.

Nicht Teil des Workflow-Graphen — ein Bibliotheks-Repo ist nur über den Rust-Graphen eingebunden.

## Build / Test

```sh
cargo build --workspace
cargo test  --workspace
```

## Polyrepo-Integration

WIE der Rust-Graph oben mechanisch verdrahtet ist: `ao-base` hängt nur von den offenen Blatt-Crates von fndn und von msgh ab — es ist ein Polyrepo-Boden. Nachgelagerte Repos hängen per Git-Tag aus `github.com/aosymphony/*` davon ab, sodass ein frischer eigenständiger Klon baut, indem er seine Geschwister holt; für die lokale gemeinsame Entwicklung lenkt eine per gitignore ausgeschlossene `[patch]`-Überschreibung in `.cargo/config.toml` (erzeugt von `ao/scripts/build/cohort-convert-to-patch.py`) diese Abhängigkeiten auf die Arbeitskopien der Geschwister um. Jedes Repo wird mit `ao/fleet/build-all.sh` gebaut und getestet. Jede Crate erbt `version` / `edition` / `rust-version` / `license` / `authors` von `[workspace.package]` in der Wurzel-`Cargo.toml`.

## Diagramme

- Jedes Bild unten wird von `aoex diag` aus einer Quelle erzeugt, die AO hält — nie von Hand gezeichnet; `aoex diag export --docs` auf dieser Seite zeichnet sie neu, und die Flotten-Gate-Prüfung check-doc-diagrams schlägt bei einem veralteten Bild fehl.
- Die Begriffe: Ein DAG (gerichteter azyklischer Graph) hat Pfeile in eine Richtung und keinen Pfad, der zurückkommt — eine Karte, eine Build-Reihenfolge, eine Kette; ein DG (gerichteter Graph) darf einen haben — die Bedarfe der Familien, ein Netzwerk, ein Zustandsautomat.

- Als UML-Komponente: was sie nutzt, wer sie nutzt, die Daemons, die sie ausliefert.

<!-- diag:view uml_component_base -->
![UML: base — Komponenten](docs/diagrams/types/uml_component_base.svg)
