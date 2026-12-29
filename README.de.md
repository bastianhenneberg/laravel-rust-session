# Laravel Rust Session

Ein Sitzungs-Treiber `database` für Anwendungen mit [Laravel for Rust](https://github.com/laravel/rust-framework), der
behält, was sich überschneidende Anfragen ablegen: Meldungen für die nächste Seite gehen nicht mehr verloren, wenn der
Browser zwei Anfragen zugleich schickt.

Das ist ein Community-Paket. Laravel stellt es nicht her, pflegt es nicht und befürwortet es nicht.

[![crates.io](https://img.shields.io/crates/v/laravel-rust-session.svg)](https://crates.io/crates/laravel-rust-session)
[![docs.rs](https://img.shields.io/docsrs/laravel-rust-session)](https://docs.rs/laravel-rust-session)
[![CI](https://github.com/bastianhenneberg/laravel-rust-session/actions/workflows/ci.yml/badge.svg)](https://github.com/bastianhenneberg/laravel-rust-session/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/crates/l/laravel-rust-session.svg)](LICENSE)

[English](README.md)

Das Framework liest eine Sitzung zu Beginn einer Anfrage und schreibt sie am Ende ganz zurück. Ein Formular wird
gespeichert und hinterlässt „Gespeichert“ für die nächste Seite; eine Anfrage, die vorher begann und danach endet, etwa
die Freigabe eines Broadcast-Kanals, schreibt die Sitzung zurück, wie sie war, und die Meldung ist weg. Mit diesem
Treiber gilt:

- **Eine Anfrage, die nichts geändert hat, überschreibt nichts.** Sie hält die Sitzung nur am Leben.
- **Zwei Änderungen zugleich bleiben beide erhalten**, Wert für Wert. Eine Meldung, die abgelegt wird, während
  eine Seite eine andere zeigt, erscheint auf der nächsten Seite.
- **Eine beendete Sitzung bleibt beendet.** Abmelden, eine neue Sitzungs-ID, ein neues Passwort oder eine gelöschte
  Zeile gelten sofort, auch für Anfragen, die gerade laufen.
- **Eine späte Antwort meldet niemanden ab.** Endet eine Anfrage, nachdem der Browser beim Anmelden oder Bestätigen des
  Passworts eine neue Sitzungs-ID bekommen hat, setzt ihre Antwort das Cookie nicht auf die alte zurück.
  Das gilt auch für eine Anfrage, die binnen einer Minute noch mit der alten ID ankommt.
- **Eine Meldung wartet auf ihre Seite.** Eine Anfrage im Hintergrund, die ohne Seite antwortet, verbraucht nicht mehr,
  was Inertia oder eine fehlgeschlagene Prüfung für die nächste Seite abgelegt hat.
- **Wer angemeldet ist, wird nie gemischt**: Konto und Fingerabdruck des Passworts kommen ganz aus einer Anfrage.
- **Keine Abfrage mehr** als beim Treiber des Frameworks, eine zum Lesen und eine zum Ablegen, solange nicht zwei
  Änderungen aufeinandertreffen oder die Sitzung inzwischen beendet ist. Eine neue Sitzungs-ID schreibt einen
  Eintrag in den Cache.
- **PostgreSQL, MySQL, MariaDB und SQLite**, mit und ohne `SESSION_ENCRYPT`.

Der Treiber nutzt Tabelle `sessions` und Konfiguration des Frameworks, wie sie sind.

## Schnellstart

Laravel for Rust 0.7 · Rust 1.99. Die Anwendung legt ihre Sitzungen in der Datenbank ab (`SESSION_DRIVER=database`).

```sh
cargo add laravel-rust-session
```

```rust
use laravel_rust_session::SessionServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(SessionServiceProvider);
    })
```

Mehr ist es nicht: keine Migration, keine Einstellung, und wer angemeldet ist, bleibt es. Ohne die Zeile ist der
Treiber des Frameworks wieder da.

Die [Anleitung auf docs.rs](https://docs.rs/laravel-rust-session) sagt, wie aus zwei Änderungen eine wird, was das
kostet und was der Treiber nicht kann.

## Warum das und nicht der Treiber des Frameworks

Der Treiber `database` des Frameworks ist der richtige, solange sich Anfragen einer Sitzung nicht überschneiden. Sobald
Seiten Teile von sich nachladen, Broadcast-Kanäle freigeben oder regelmäßig nachfragen, tun sie das. Laravel für PHP
antwortet darauf mit `Route::block()`, einer Sperre je Sitzung, die man Route für Route einschaltet, und Anfragen warten
aufeinander. Hier wartet niemand, und keine Route muss es verlangen.

Die Treiber `file`, `redis`, `memory` und `cookie` bleiben die des Frameworks; ist einer davon eingestellt, ändert der
Provider nichts.

## Stand

Jung und in Bewegung mit Laravel for Rust (0.x). Eine Minor-Version kann deinen Code brechen; jeder Bruch steht im
[CHANGELOG](CHANGELOG.md) mit den Schritten zum Aktualisieren. Sicherheitskorrekturen bekommt die neueste
Minor-Version: Eine Lücke meldest du vertraulich, wie in [SECURITY.md](SECURITY.md) beschrieben.

## Lizenz

MIT, siehe [LICENSE](LICENSE).
