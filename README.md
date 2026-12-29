<p align="center">
  <img src="design/logo.svg" alt="Логотип RustCloud" width="88" height="88" />
</p>

<h1 align="center">RustCloud</h1>

<p align="center">
  <strong>Русский</strong> · <a href="README.en.md">English</a>
</p>

<p align="center">
  Нативный десктопный клиент SoundCloud для Windows на Rust с GPU-интерфейсом Rune.
</p>

<p align="center">
  <a href="https://github.com/rustcloud-app/RustCloud/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/rustcloud-app/RustCloud/actions/workflows/ci.yml/badge.svg" /></a>
  <a href="https://github.com/rustcloud-app/RustCloud/releases"><img alt="Release" src="https://img.shields.io/github/v/release/rustcloud-app/RustCloud?include_prereleases&label=release&color=orange" /></a>
  <img alt="Rust 1.99.1" src="https://img.shields.io/badge/rust-1.99.1-orange?logo=rust&logoColor=white" />
  <img alt="Windows" src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" />
  <img alt="License MIT" src="https://img.shields.io/badge/license-MIT-blue" />
</p>

RustCloud воспроизводит треки SoundCloud напрямую, без Electron, Chromium и встроенного браузера. Декодирование аудио, 10-полосный эквалайзер, FFT-анализ, HTTP-стриминг и локальная база SQLite работают вне потока интерфейса.

## Что уже работает

| Раздел | Возможности |
| --- | --- |
| **Аудиодвижок** | `symphonia` (MP3, AAC, Ogg/Vorbis, Opus/WebM, FLAC, WAV) + `cpal` через lock-free кольцевой буфер (`rtrb`), стриминг HLS `.m3u8` с точной перемоткой по `#EXTINF`, 10-полосный biquad-эквалайзер, нормализация громкости, выбор устройства вывода. |
| **Интерфейс и навигация** | GPU-рендер на закреплённом `anomalyco/rune`, экраны Главная / Тренды / Лента / Библиотека / Артист / Трек / Настройки, плавающий док плеера с живой FFT-волной, поиск и разбор ссылок `Ctrl+K`, кастомные квадратные кнопки окна, меню в трее, кнопки мыши назад/вперёд. |
| **Live Lyrics** | Онлайн-поиск (`lrclib.net` основной, NetEase запасной), полноэкранное караоке, локальная транскрибация через `whisper.cpp` (`Base`, `Small`, `Turbo`) или `GigaAM v3 INT8` от Сбера (`sherpa-onnx` с разбиением по токенным таймкодам SentencePiece), выбор модели/языка на один запуск без изменения настроек по умолчанию. |
| **Редактор LRC** | Редактирование текста и точного таймкода `MM:SS.cs`, клик по времени для подстановки текущей позиции, сдвиг ±0.5 с, разделение/удаление строк, `Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z` (включая русскую раскладку), отмена к снимку, сброс к версии `lrclib.net`, импорт и экспорт `.lrc`. |
| **Библиотека и кэш** | Лайки SoundCloud, локальные лайки и плейлисты в SQLite (с подгрузкой реальных обложек), история прослушиваний, дизлайки, репосты, LRU-кэш обложек и аудио, отдельная невытесняемая папка офлайн-загрузок. |
| **Приватность и вход** | Гостевой режим с автоизвлечением `client_id`; опциональный вход с хранением `oauth_token` только в Диспетчере учётных данных Windows (`keyring`). Логи маскируют `OAuth`, `oauth_token` и `client_id`. |

## Архитектура

```mermaid
flowchart LR
    UI["Поток UI (Rune / wgpu)"] -->|BackendCmd| BG["Координатор и Tokio Runtime"]
    BG --> API["rustcloud-api (SoundCloud v2 + LRCLIB)"]
    BG --> DB["rustcloud-storage (SQLite WAL + DiskCache + Keyring)"]
    BG --> AUD["rustcloud-audio (symphonia + EQ + FFT)"]
    AUD -->|rtrb lock-free ring| OUT["Аудиопоток cpal"]
    BG -->|BackendEvent| UI
```

Крейты workspace: `rustcloud-core`, `rustcloud-theme`, `rustcloud-storage`, `rustcloud-api`, `rustcloud-audio`, `rustcloud-auth`, `rustcloud-app`. Подробнее про потоки и границы крейтов: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Быстрый старт (Windows)

Нужны: Rust `1.99.1` (закреплён в `rust-toolchain.toml`), MSVC Build Tools и Windows 10/11 с поддержкой DirectX 12 или Vulkan.

```powershell
# Проверка форматирования, clippy (-D warnings) и всех тестов
.\scripts\check.ps1

# Запуск приложения
cargo run -p rustcloud-app

# Сборка release-версии (LTO + strip)
cargo build --release -p rustcloud-app
```

Готовый файл: `target\release\rustcloud-app.exe`.

## Фактические замеры (`v0.1.0`, release Windows x64)

| Метрика | Факт | Ориентир |
| --- | --- | --- |
| Размер `rustcloud-app.exe` (stripped, thin LTO, встроенные шрифты) | `59.19 МБ` | `< 25 МБ` (превышено из-за `rune` / `wgpu` / `parley` / шрифтов) |
| Размер портативного архива `rustcloud-win-x64.zip` | `25.19 МБ` | - |
| Peak Working Set при инициализации (release) | `98.9 - 108.3 МБ` | `< 120 МБ` |
| Холодный старт / CPU в фоне (Eco) | измеряется на живом окне | `< 400 мс` / `< 0.5%` |

<details>
<summary><strong>Горячие клавиши</strong></summary>

| Клавиша | Действие |
| --- | --- |
| `Space` | Пауза / Воспроизведение |
| `Ctrl+K` | Поиск и открытие ссылок SoundCloud |
| `Esc` | Закрыть оверлей или выйти из редактирования LRC |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Назад / Вперёд в редакторе `.lrc` |
| Медиаклавиши | Play / Pause / Next / Prev |
| Кнопки мыши назад / вперёд | Навигация по истории экранов |

</details>

<details>
<summary><strong>Известные ограничения SoundCloud API</strong></summary>

RustCloud не обходит капчи, не решает PoW-проверки и не пропускает токены пользователей через сторонние серверы.

- **Комментарии по таймкодам (`POST /tracks/{id}/comments`)**: закрыты капчей, отправка отключена.
- **Серверная подписка (`POST /me/followings/{id}`)**: SoundCloud отвечает `HTTP 403` со ссылкой на капчу DataDome (`geo.captcha-delivery.com`). Отписка (`DELETE`) на сервере проходит; новые подписки сохраняются локально в SQLite.
- **Лайки и репосты**: отправляются напрямую на SoundCloud с локальным сохранением в SQLite, если трек вернул `403` или `404`.

</details>

## Документация

- [ROADMAP.md](ROADMAP.md): что сделано и что запланировано.
- [Design.md](Design.md): дизайн-система, шрифты (`Inter` + `OpenMono`) и правила вёрстки.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): крейты, потоки и профили сборки.
- [docs/LYRICS.md](docs/LYRICS.md): онлайн-поиск текстов, `whisper.cpp`, `GigaAM v3` и редактор `.lrc`.
- [docs/DATA_AND_SECURITY.md](docs/DATA_AND_SECURITY.md): пути к данным, Windows Credential Manager и маскирование логов.

## Лицензия

Проект распространяется по лицензии [MIT](LICENSE). RustCloud является независимым клиентом и не связан с SoundCloud.
