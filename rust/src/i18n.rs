use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Language {
    #[default]
    English = 0,
    Russian = 1,
    German = 2,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::English, Self::Russian, Self::German];

    pub fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Russian => "Русский",
            Self::German => "Deutsch",
        }
    }
}

// Existing tests use Russian messages as fixtures. The application's saved default is English.
#[cfg(test)]
static LANGUAGE: AtomicU8 = AtomicU8::new(Language::Russian as u8);
#[cfg(not(test))]
static LANGUAGE: AtomicU8 = AtomicU8::new(Language::English as u8);

pub fn language() -> Language {
    match LANGUAGE.load(Ordering::Relaxed) {
        1 => Language::Russian,
        2 => Language::German,
        _ => Language::English,
    }
}

pub fn set_language(language: Language) {
    LANGUAGE.store(language as u8, Ordering::Relaxed);
}

const TEXT: &[(&str, &str, &str)] = &[
    ("Открыть повтор", "Open replay", "Replay öffnen"),
    ("Моменты для разбора", "Review these moments", "Stellen zum Üben"),
    ("Смещение", "Mean offset", "Versatz"),
    ("Промахи", "Misses", "Fehlschläge"),
    ("Серии", "Runs", "Serien"),
    ("Самая длинная", "Longest run", "Längste Serie"),
    ("Стабильный темп", "Stable speed", "Stabiles Tempo"),
    ("В центре", "On centre", "Im Zentrum"),
    ("Джампы", "Jumps", "Sprünge"),
    ("Разброс", "Spread", "Streuung"),
    ("Целься чуть позже. Повтори отмеченный фрагмент на половинной скорости и следи за ритмом.", "Tap a little later. Replay the marked section at half speed and follow the beat.", "Tippe etwas später. Schau dir die Stelle bei halbem Tempo an und achte auf den Takt."),
    ("Нажимай чуть раньше. Проверь, успевает ли курсор к моменту нажатия.", "Tap a little earlier. Check whether the cursor reaches the circle in time.", "Tippe etwas früher. Prüfe, ob der Cursor rechtzeitig im Kreis ist."),
    ("Среднее близко к нулю. Проверь отдельные выбросы и переходы между клавишами.", "The average is near zero. Check outliers and key changes.", "Der Mittelwert liegt nahe null. Prüfe Ausreißer und Tastenwechsel."),
    ("Для оценки тайминга нужно больше попаданий.", "More hits are needed to judge timing.", "Für eine Timing-Analyse sind mehr Treffer nötig."),
    ("Сравни положение пера в начале и конце движения. Проверь смещение на другой карте перед сменой области.", "Check pen position at both ends of the movement. Verify the offset on another map before changing area.", "Prüfe die Stiftposition am Anfang und Ende der Bewegung. Vergleiche den Versatz vor einer Änderung auf einer anderen Map."),
    ("Проверь, где заканчивается движение на джампах. Сначала добейся остановки в центре на меньшей скорости.", "Check where jumps end. Practise stopping in the centre at lower speed first.", "Prüfe die Endpunkte deiner Sprünge. Übe zuerst langsamer, in der Mitte anzuhalten."),
    ("На плотных участках больше промахов. Разбери их медленно, следя за следующей парой кругов.", "More misses in dense sections. Review them slowly and look ahead to the next pair of circles.", "Mehr Fehler in dichten Passagen. Schau sie langsam an und achte auf die nächsten beiden Kreise."),
    ("По одной карте нельзя определить комфортный AR. Сравни пропуски на картах близкой скорости.", "One map cannot establish a comfortable AR. Compare misses on maps with similar speeds.", "Eine Map reicht für den passenden AR nicht aus. Vergleiche Fehler bei ähnlichem Tempo."),
    ("К концу серий точность падает. Снизь темп на 5–10 BPM и проверь, сохраняется ли ритм в конце.", "Precision drops towards the end. Lower the tempo by 5–10 BPM and check the last notes.", "Die Genauigkeit sinkt am Ende. Reduziere das Tempo um 5–10 BPM und prüfe die letzten Noten."),
    ("Сравни первые и последние ноты самой длинной серии. Увеличивай длину до повышения темпа.", "Compare the first and last notes of the longest run. Extend the run before increasing speed.", "Vergleiche Anfang und Ende der längsten Serie. Verlängere sie vor der nächsten Temposteigerung."),
    ("Стабильный темп требует 7 из 8 попаданий в пределах ±30 мс.", "Stable speed requires 7 of 8 hits within ±30 ms.", "Stabiles Tempo erfordert 7 von 8 Treffern innerhalb ±30 ms."),
    ("Нужны серии от 8 кругов с ровным интервалом до 150 мс.", "Needs runs of at least 8 circles with even gaps up to 150 ms.", "Benötigt Serien von mindestens 8 Kreisen mit gleichmäßigen Abständen bis 150 ms."),
    ("Тайминг", "Timing", "Timing"),
    ("За 2 с до момента", "2 s before", "2 s vorher"),
    ("Сложность карты", "Map difficulty", "Schwierigkeit"),
    ("Пики", "Peaks", "Spitzen"),
    ("Нажми на график, чтобы открыть повтор", "Click the chart to open the replay", "Klicke für das Replay auf das Diagramm"),
    ("Разметка по записи приблизительная", "Estimated from the recording", "Schätzung aus der Aufnahme"),
    ("Нажатия по времени", "Presses over time", "Anschläge im Verlauf"),
    ("Данные по кадрам повтора", "Based on replay frames", "Aus Replay-Frames"),
    ("Раньше", "Early", "Früh"),
    ("Позже", "Late", "Spät"),
    ("Все", "All", "Alle"),
    ("Нет отметок для этого фильтра", "No markers for this filter", "Keine Markierungen für diesen Filter"),
    ("Внутреннее свечение", "Inner glow", "Inneres Leuchten"),
    ("Внешнее свечение", "Outer glow", "Äußeres Leuchten"),
    ("0% отключает выбранное свечение.", "0% disables the selected glow.", "0 % deaktiviert das gewählte Leuchten."),
    ("Сложность ★", "Star rating ★", "Sterne ★"),
    ("Наружу", "Outward", "Nach außen"),
    ("Область планшета", "Tablet area", "Tablet-Fläche"),
    ("Таппинг", "Tapping", "Tapping"),
    ("Аим", "Aim", "Aim"),
    ("Ридинг", "Reading", "Reading"),
    ("Стамина", "Stamina", "Ausdauer"),
    ("Спид", "Speed", "Geschwindigkeit"),
    ("Открыть оверлей", "Open overlay", "Overlay öffnen"),
    ("Скрыть", "Hide", "Ausblenden"),
    ("Автозапись: вкл / выкл", "Auto recording: on / off", "Auto-Aufnahme: ein / aus"),
    ("Настройки", "Settings", "Einstellungen"),
    ("Выход", "Exit", "Beenden"),
    ("в очереди", "queued", "in Warteschlange"),
    ("поиск источника…", "finding source…", "Quelle suchen…"),
    ("проверка .osz…", "verifying .osz…", ".osz prüfen…"),
    ("готово", "done", "fertig"),
    ("отменено", "cancelled", "abgebrochen"),
    ("Готово к записи", "Ready to record", "Aufnahmebereit"),
    ("Запись активна", "Recording active", "Aufnahme läuft"),
    ("Нет нажатий", "No key presses", "Keine Tastendrücke"),
    ("Запустите osu! stable для поиска карты", "Launch osu! stable to find the beatmap", "Starte osu! stable, um die Beatmap zu finden"),
    ("Синхронизация карты…", "Synchronizing beatmap…", "Beatmap wird synchronisiert…"),
    ("Анализ готов", "Analysis complete", "Analyse fertig"),
    ("Ожидание карты", "Waiting for beatmap", "Warte auf Beatmap"),
    ("Аналитика", "Analytics", "Analyse"),
    ("Запишите игровую сессию или выберите повтор.", "Record a play session or select a replay.", "Nimm eine Spielsitzung auf oder wähle ein Replay."),
    ("Завершить запись", "Stop recording", "Aufnahme beenden"),
    ("Начать запись", "Start recording", "Aufnahme starten"),
    ("Повтор .osr", "Replay .osr", "Replay .osr"),
    ("Карта .osu", "Beatmap .osu", "Beatmap .osu"),
    ("Просмотр повтора и ошибок", "View replay and mistakes", "Replay und Fehler ansehen"),
    ("Выберите папку загрузок.", "Select a downloads folder.", "Wähle einen Download-Ordner."),
    ("Загрузка случайных карт…", "Loading random beatmaps…", "Zufällige Beatmaps werden geladen…"),
    ("Поиск карт…", "Searching beatmaps…", "Beatmaps werden gesucht…"),
    ("Карты", "Maps", "Beatmaps"),
    ("Аккаунт подключён", "Account connected", "Konto verbunden"),
    ("Профиль", "Profile", "Profil"),
    ("Выйти", "Sign out", "Abmelden"),
    ("Подключение аккаунта osu!…", "Connecting osu! account…", "osu!-Konto wird verbunden…"),
    ("Войти в аккаунт osu!", "Sign in to osu!", "Bei osu! anmelden"),
    ("Поиск по названию или ссылке", "Search by title or link", "Nach Titel oder Link suchen"),
    ("★ от", "★ from", "★ von"),
    ("до", "to", "bis"),
    ("Длительность", "Duration", "Dauer"),
    ("От", "From", "Von"),
    ("Применить", "Apply", "Anwenden"),
    ("Перетащите или введите минуты и секунды, например 2:30", "Drag or type minutes and seconds, e.g. 2:30", "Ziehen oder Minuten und Sekunden eingeben, z. B. 2:30"),
    ("Нет карт в этом диапазоне времени", "No beatmaps in this duration range", "Keine Beatmaps in diesem Zeitbereich"),
    ("Применить ★", "Apply ★", "★ anwenden"),
    ("Сбросить", "Reset", "Zurücksetzen"),
    ("Жанр", "Genre", "Genre"),
    ("Случайные карты", "Random beatmaps", "Zufällige Beatmaps"),
    ("Результаты поиска", "Search results", "Suchergebnisse"),
    ("↻ Обновить", "↻ Refresh", "↻ Aktualisieren"),
    ("Отменить все", "Cancel all", "Alle abbrechen"),
    ("Очистить", "Clear", "Leeren"),
    ("Отменить", "Cancel", "Abbrechen"),
    ("↻ Повторить", "↻ Retry", "↻ Erneut versuchen"),
    ("Громкость превью", "Preview volume", "Vorschau-Lautstärke"),
    ("подходящих", "matching", "passende"),
    ("сложностей", "difficulties", "Schwierigkeiten"),
    ("↻ Скачать снова", "↻ Download again", "↻ Erneut herunterladen"),
    ("↓ Скачать", "↓ Download", "↓ Herunterladen"),
    ("… Загрузка превью", "… Loading preview", "… Vorschau laden"),
    ("■ Остановить", "■ Stop", "■ Stopp"),
    ("▶ Повторить", "▶ Replay", "▶ Wiederholen"),
    ("▶ Прослушать", "▶ Listen", "▶ Anhören"),
    ("В osu!", "Open in osu!", "In osu! öffnen"),
    ("Загрузка превью трека…", "Loading track preview…", "Titelvorschau wird geladen…"),
    ("В очереди на загрузку…", "Queued for download…", "Download in Warteschlange…"),
    ("Поиск источника…", "Finding source…", "Quelle wird gesucht…"),
    ("Проверка целостности архива .osz…", "Verifying .osz archive integrity…", ".osz-Archiv wird geprüft…"),
    ("передана в osu!", "sent to osu!", "an osu! übergeben"),
    ("нажмите «В osu!» для импорта", "select Open in osu! to import", "zum Import In osu! öffnen wählen"),
    ("Загрузка отменена. Можно повторить.", "Download cancelled. You can retry.", "Download abgebrochen. Du kannst es erneut versuchen."),
    ("Отмена всех загрузок…", "Cancelling all downloads…", "Alle Downloads werden abgebrochen…"),
    ("Импортировать файл .osz", "Import .osz file", ".osz-Datei importieren"),
    ("Выбрать папку загрузок", "Choose downloads folder", "Download-Ordner wählen"),
    ("Выберите папку загрузок", "Select downloads folder", "Download-Ordner auswählen"),
    ("«▶ Прослушать» включает 10-секундное превью трека с официального сервера osu! (b.ppy.sh) до скачивания карты.", "▶ Listen plays a 10-second preview of the track from the official osu! server (b.ppy.sh) before downloading the beatmap.", "▶ Anhören spielt vor dem Download eine 10-sekündige Titelvorschau vom offiziellen osu!-Server (b.ppy.sh)."),
    ("Загрузки идут через разрешённое зеркало hinai (mirror.hinamizawa.ai). Готовые .osz автоматически передаются в osu! stable.", "Downloads use the hinai mirror (mirror.hinamizawa.ai). Completed .osz files are automatically sent to osu! stable.", "Downloads nutzen den hinai-Mirror (mirror.hinamizawa.ai). Fertige .osz-Dateien werden automatisch an osu! stable übergeben."),
    ("Общие", "General", "Allgemein"),
    ("Панели", "Panels", "Panels"),
    ("Визуализатор", "Visualizer", "Visualizer"),
    ("Клавиши", "Keys", "Tasten"),
    ("Расположение", "Layout", "Position"),
    ("Свечение", "Glow", "Leuchten"),
    ("Результаты после карты","Show results after play","Ergebnis nach dem Spielen"),
    ("Размытие меню","Menu blur","Menüunschärfe"),
    ("Усиливает свечение виджетов каждые 100 комбо.","Boosts widget glow every 100 combo.","Verstärkt das Leuchten der Widgets alle 100 Combo-Punkte."),
    ("Короткое размытие окна osu! при открытии через Shift + Tab.","Briefly blurs osu! when opening the overlay with Shift + Tab.","Beim Öffnen mit Shift + Tab wird osu! kurz weichgezeichnet."),
    ("Личный рекорд","Personal best","Persönlicher Rekord"),
    ("Карта завершена","Beatmap complete","Beatmap abgeschlossen"),
    ("Результат по нажатиям","Estimated from taps","Aus Tastenanschlägen geschätzt"),
    ("Макс. комбо","Max combo","Max. Combo"),
    ("Точность","Accuracy","Genauigkeit"),
    ("Предпросмотр на экране", "On-screen preview", "Bildschirmvorschau"),
    ("Показывать счётчик PP", "Show PP counter", "PP-Zähler anzeigen"),
    ("Включить аналитику", "Enable analytics", "Analyse aktivieren"),
    ("Запись игры приостановлена, кнопка аналитики скрыта.", "Recording is paused and the analytics button is hidden.", "Aufnahme pausiert, Analyse-Schaltfläche ausgeblendet."),
    ("Автоматическая запись", "Automatic recording", "Automatische Aufnahme"),
    ("Сбросить настройки", "Reset settings", "Einstellungen zurücksetzen"),
    ("Боковые панели", "Side panels", "Seitenpanels"),
    ("Кнопка «Аналитика»", "Analytics button", "Analyse-Schaltfläche"),
    ("Кнопка «Карты»", "Maps button", "Beatmap-Schaltfläche"),
    ("Непрозрачность", "Opacity", "Deckkraft"),
    ("Положение X", "Position X", "Position X"),
    ("Положение Y", "Position Y", "Position Y"),
    ("Вертикально", "Vertical", "Vertikal"),
    ("Горизонтально", "Horizontal", "Horizontal"),
    ("Клавиши таппинга", "Tapping keys", "Tapping-Tasten"),
    ("Нажмите клавишу…", "Press a key…", "Taste drücken…"),
    ("Левая", "Left", "Links"),
    ("Правая", "Right", "Rechts"),
    ("Выйти из программы", "Exit application", "Anwendung beenden"),
    ("Готово", "Done", "Fertig"),
    ("Вход выполнен. Windows не удалось сохранить сессию.", "Signed in. Windows could not save the session.", "Angemeldet. Windows konnte die Sitzung nicht speichern."),
    ("Вход прерван", "Sign-in interrupted", "Anmeldung unterbrochen"),
    ("Поиск прерван", "Search interrupted", "Suche unterbrochen"),
    ("☁  Карты", "☁  Maps", "☁  Beatmaps"),
    ("А\nН\nА\nЛ\nИ\nТ\nИ\nК\nА", "A\nN\nA\nL\nY\nT\nI\nC\nS", "A\nN\nA\nL\nY\nS\nE"),
    ("☁\nК\nА\nР\nТ\nЫ", "☁\nM\nA\nP\nS", "☁\nM\nA\nP\nS"),
    ("OsuGlass — вход в osu!", "OsuGlass — osu! sign-in", "OsuGlass — osu!-Anmeldung"),
    ("Подключить аккаунт osu!", "Connect osu! account", "osu!-Konto verbinden"),
    ("Однократно создайте OAuth-приложение в своём аккаунте с именем OsuGlass.", "Create an OAuth application named OsuGlass in your account once.", "Erstelle einmalig eine OAuth-Anwendung namens OsuGlass in deinem Konto."),
    ("Открыть настройки OAuth", "Open OAuth settings", "OAuth-Einstellungen öffnen"),
    ("Копировать", "Copy", "Kopieren"),
    ("Разрешите вход на сайте osu!…", "Authorize sign-in on the osu! website…", "Anmeldung auf der osu!-Website bestätigen…"),
    ("Войти через osu!", "Sign in with osu!", "Mit osu! anmelden"),
    ("Введите Client ID и Client Secret.", "Enter your Client ID and Client Secret.", "Gib Client ID und Client Secret ein."),
    ("Введите числовой Client ID.", "Enter a numeric Client ID.", "Gib eine numerische Client ID ein."),
    ("Вход подтверждается на официальном сайте. Данные OAuth сохраняются зашифрованными средствами Windows.", "Sign-in is confirmed on the official website. Windows encrypts stored OAuth data.", "Die Anmeldung wird auf der offiziellen Website bestätigt. Windows verschlüsselt gespeicherte OAuth-Daten."),
    ("Поиск карт osu!", "Search osu! beatmaps", "osu!-Beatmaps suchen"),
    ("Поиск карт", "Beatmap search", "Beatmap-Suche"),
    ("Название, артист, ссылка или ID набора", "Title, artist, link or set ID", "Titel, Künstler, Link oder Set-ID"),
    ("Скачать карту", "Download beatmap", "Beatmap herunterladen"),
    ("Найти карты", "Find beatmaps", "Beatmaps finden"),
    ("Передать скачанную карту в osu!", "Send downloaded beatmap to osu!", "Heruntergeladene Beatmap an osu! senden"),
    ("Поиск и загрузка работают без ключей: файлы отдаёт разрешённое зеркало hinai (mirror.hinamizawa.ai). Вход в аккаунт osu! нужен только для профиля.", "Search and downloads work without API keys through the hinai mirror (mirror.hinamizawa.ai). An osu! account is needed for your profile.", "Suche und Downloads funktionieren ohne API-Schlüssel über den hinai-Mirror (mirror.hinamizawa.ai). Ein osu!-Konto wird für das Profil benötigt."),
    ("Открыть каталог на сайте", "Open catalog on website", "Katalog auf Website öffnen"),
    ("Glass / Просмотр повтора", "Glass / Replay viewer", "Glass / Replay-Viewer"),
    ("Авто", "Auto", "Auto"),
    ("Вверх", "Up", "Oben"),
    ("Вниз", "Down", "Unten"),
    ("Влево", "Left", "Links"),
    ("Вправо", "Right", "Rechts"),
    ("Столбики", "Bars", "Balken"),
    ("Волна", "Wave", "Welle"),
    ("Точки", "Dots", "Punkte"),
    ("Интенсивность", "Intensity", "Intensität"),
    ("Радиус", "Radius", "Radius"),
    ("Цвет свечения", "Glow color", "Leuchtfarbe"),
    ("0% полностью отключает свечение.", "0% disables glow completely.", "0 % deaktiviert das Leuchten vollständig."),
    ("А", "A", "A"),
    ("К", "M", "M"),
    ("Кнопка «Аналитика» (вместе с кнопкой настроек) — перетащите мышью", "Analytics button (with settings gear) — drag to move", "Analyse-Schaltfläche (mit Einstellungen) – zum Verschieben ziehen"),
    ("Кнопка «Карты» — перетащите мышью", "Maps button — drag to move", "Beatmap-Schaltfläche – zum Verschieben ziehen"),
    ("Звуковой визуализатор — перетащите мышью", "Audio visualizer — drag to move", "Audio-Visualizer – zum Verschieben ziehen"),
    ("Визуализация нажатий — перетащите мышью", "Key overlay — drag to move", "Tasten-Overlay – zum Verschieben ziehen"),
    ("Во время игры", "During gameplay", "Während des Spiels"),
    ("Название карты внизу экрана", "Beatmap title at the bottom", "Beatmap-Titel unten"),
    ("Встроенная оценка PP по карте и нажатиям. DT и HT определяются по темпу.", "Built-in PP estimate based on the map and taps. DT and HT are inferred from timing.", "PP-Schätzung aus Beatmap und Tastenanschlägen. DT und HT werden am Tempo erkannt."),
    ("PP по данным osu! stable", "Use osu! stable data for PP", "PP aus osu! stable lesen"),
    ("Читает память игры для PP и синхронизации пульсации. Моды определяются автоматически. Прочерк означает, что данные недоступны.", "Reads game memory for PP and pulse timing. Mods are detected automatically. A dash means data is unavailable.", "Liest den Spielspeicher für PP und die Synchronisierung der Pulse. Mods werden automatisch erkannt. Ein Strich bedeutet, dass keine Daten verfügbar sind."),
    ("Моды для PP", "PP mods", "PP-Mods"),
    ("Эффекты", "Effects", "Effekte"),
    ("Искры", "Sparks", "Funken"),
    ("Свет по темпу", "Speed glow", "Tempoleuchten"),
    ("Перегрев", "Heat", "Hitze"),
    ("Градиент", "Gradient", "Farbverlauf"),
    ("Палитра", "Palette", "Palette"),
    ("Отражение", "Reflection", "Spiegelung"),
    ("Частицы", "Floating particles", "Partikel"),
    ("Световое кольцо в начале самых сильных пиков сложности.", "A light ring at the start of the strongest difficulty peaks.", "Ein Lichtring zu Beginn der stärksten Schwierigkeitsspitzen."),
    ("Светящиеся частицы медленно поднимаются над графиком.", "Glowing particles slowly drift upward.", "Leuchtende Partikel steigen langsam auf."),
    ("Цветные контуры на пиках сложности.", "Subtle color separation during difficulty peaks.", "Leichte Farbtrennung bei Schwierigkeitsspitzen."),
    ("Затухающее отражение доступно в стиле «Столбики».", "A fading mirror image is available in Bars mode.", "Eine verblassende Spiegelung ist im Balkenmodus verfügbar."),
    ("Плавный переход между тремя выбранными цветами.", "Cycle smoothly between three selected colors.", "Fließender Wechsel zwischen drei gewählten Farben."),
    ("При нажатии волна расходится внутри клавиши.", "A ripple spreads inside the key on press.", "Beim Drücken breitet sich eine Welle in der Taste aus."),
    ("Искры при отпускании клавиши.", "Sparks fly when you release a key.", "Beim Loslassen der Taste sprühen Funken."),
    ("Чем быстрее нажатия, тем ярче свечение клавиши.", "Faster taps brighten the glow of each key.", "Je schneller die Anschläge, desto heller leuchtet die Taste."),
    ("На длинных стримах клавиша нагревается и остывает в паузах.", "Keys warm up during long streams and cool down during pauses.", "Bei langen Streams werden die Tasten wärmer und kühlen in Pausen wieder ab."),
    ("Полоски плавно растворяются к концу.", "Hold trails gradually fade toward the tip.", "Die Tastenspuren verblassen zum Ende hin."),
    ("Подбирает цвета виджетов и панелей по фону карты. В предпросмотре используется бирюзовый пример.", "Matches widget and panel colors to the beatmap background. The preview uses a turquoise sample.", "Passt die Farben der Widgets und Menüs an den Beatmap-Hintergrund an. Die Vorschau zeigt ein türkisfarbenes Beispiel."),
    ("Подсвечивает края игрового окна в такт даже при скрытом визуализаторе.", "Lights up the game window edges to the beat even when the visualizer is hidden.", "Beleuchtet die Fensterränder im Takt, auch wenn der Visualizer ausgeblendet ist."),
    ("Плавные переливы света за визуализатором.", "Shifting ribbons of light behind the visualizer.", "Fließende Lichtbänder hinter dem Visualizer."),
    ("Сияние и искры на дропе", "Drop glow and sparks", "Leuchten und Funken beim Drop"),
    ("Пульсация в такт и волна на дропе", "Beat pulse and drop wave", "Puls im Takt und Welle beim Drop"),
    ("Звуковой визуализатор", "Audio visualizer", "Audio-Visualizer"),
    ("Стиль", "Style", "Stil"),
    ("Высота (%)", "Height (%)", "Höhe (%)"),
    ("Ширина (%)", "Width (%)", "Breite (%)"),
    ("Ширина", "Width", "Breite"),
    ("Высота", "Height", "Höhe"),
    ("Чувствительность", "Sensitivity", "Empfindlichkeit"),
    ("Визуализация нажатий клавиш", "Key overlay", "Tasten-Overlay"),
    ("Полоски удержания клавиш", "Key hold trails", "Tasten-Haltespuren"),
    ("Длина линий", "Trail length", "Spurlänge"),
    ("Толщина линий", "Trail thickness", "Spurdicke"),
    ("Толщина относительно размера клавиши", "Thickness relative to key size", "Dicke relativ zur Tastengröße"),
    ("Прозрачность линий", "Trail transparency", "Spurtransparenz"),
    ("0% — полностью видимые линии, 100% — невидимые", "0% — fully visible trails, 100% — invisible", "0 % – Spuren sichtbar, 100 % – unsichtbar"),
    ("Цвет полосок", "Trail color", "Spurfarbe"),
    ("Скорость полосок", "Trail speed", "Spurgeschwindigkeit"),
    ("Направление", "Direction", "Richtung"),
    ("Количество нажатий каждой клавиши", "Per-key press count", "Anschläge pro Taste"),
    ("Размер", "Size", "Größe"),
    ("Перемещение по экрану", "Screen positioning", "Bildschirmposition"),
    ("Перетащите кнопки, клавиши и визуализатор мышью по мини-карте или задайте положение ползунками.", "Drag the buttons, keys and visualizer on the mini-map or use the position sliders.", "Ziehe Schaltflächen, Tasten und Visualizer auf der Mini-Karte oder nutze die Positionsregler."),
    ("Сбросить положение", "Reset positions", "Positionen zurücksetzen"),
    ("Раннее нажатие", "Early hit", "Zu früher Treffer"),
    ("Позднее нажатие", "Late hit", "Zu später Treffer"),
    ("Ошибка аима", "Aim error", "Aim-Fehler"),
    ("Промах (оценка)", "Miss (estimated)", "Verfehlt (geschätzt)"),
    ("Просмотр последней сессии", "Last play session", "Letzte Spielsitzung"),
    ("Карта ещё не синхронизирована", "Beatmap not synchronized yet", "Beatmap noch nicht synchronisiert"),
    ("Синхронизированная запись · тайминг оценочный", "Synchronized recording · estimated timing", "Synchronisierte Aufnahme · geschätztes Timing"),
    ("Игровой повтор · отметки ошибок по кадрам", "Replay · frame-based error markers", "Replay · Fehler auf Basis der Frames"),
    ("Шкала времени", "Timeline", "Zeitleiste"),
    ("Ⅱ Пауза", "Ⅱ Pause", "Ⅱ Pause"),
    ("▶ Воспроизвести", "▶ Play", "▶ Abspielen"),
    ("Раннее · позднее · аим · промах", "Early · late · aim · miss", "Früh · spät · Aim · verfehlt"),
    (" Синхронизация оценочная.", " Synchronization is estimated.", " Synchronisierung ist geschätzt."),
    (" Оценка по кадрам повтора.", " Estimate based on replay frames.", " Schätzung anhand der Replay-Frames."),
    ("Сравните рассеяние при разных областях планшета. Для рекомендации в мм нужны размеры драйвера.", "Compare dispersion across tablet areas. Driver dimensions are needed for recommendations in millimeters.", "Vergleiche die Streuung bei verschiedenen Tablet-Flächen. Für Empfehlungen in Millimetern sind Treiberabmessungen nötig."),
    ("Для оценки джампов нужно больше длинных перемещений.", "More long cursor movements are needed to assess jumps.", "Für die Jump-Analyse sind mehr lange Cursorbewegungen nötig."),
    ("Средняя ошибка", "Average error", "Durchschnittlicher Fehler"),
    ("В радиусе", "Inside radius", "Im Radius"),
    ("UR (оценка)", "UR (estimated)", "UR (geschätzt)"),
    ("Центральные", "Centered hits", "Zentrierte Treffer"),
    ("AR карты", "Beatmap AR", "Beatmap-AR"),
    ("Без нажатия", "No hit", "Kein Treffer"),
    ("Начало серии", "Stream start", "Stream-Anfang"),
    ("Конец серии", "Stream end", "Stream-Ende"),
    ("Темп карты (пик)", "Peak beatmap BPM", "Max. BPM"),
    ("Точный темп (пик)", "Peak accurate BPM", "Maximale präzise BPM"),
    ("Размах X", "X-axis span", "X-Ausdehnung"),
    ("Позиции", "Positions", "Positionen"),
    ("Для рекомендации площади нужны размеры области и попадания по целям.", "Tablet area recommendations require dimensions and target hits.", "Für Empfehlungen zur Tablet-Fläche sind Abmessungen und Zieltreffer nötig."),
    ("Канал 1", "Channel 1", "Kanal 1"),
    ("Канал 2", "Channel 2", "Kanal 2"),
    ("Для оценки тайминга нужен битмап.", "A beatmap is required to assess timing.", "Zur Timing-Analyse ist eine Beatmap erforderlich."),
    ("Путь курсора", "Cursor path", "Cursorpfad"),
    ("Путь измерен в нормированных координатах экрана.", "Path measured in normalized screen coordinates.", "Pfad in normalisierten Bildschirmkoordinaten gemessen."),
    ("Время в игре", "Play time", "Spielzeit"),
    ("Нажатия", "Key presses", "Tastendrücke"),
    ("Для оценки чтения нужны несколько карт разного AR.", "Reading analysis requires beatmaps with different AR.", "Reading-Analyse erfordert Beatmaps mit unterschiedlichem AR."),
    ("Первая половина", "First half", "Erste Hälfte"),
    ("Вторая половина", "Second half", "Zweite Hälfte"),
    ("Сравнение половин показывает изменение темпа.", "Comparing halves shows the change in speed.", "Der Vergleich der Hälften zeigt die Tempoänderung."),
    ("Пиковый темп", "Peak speed", "Spitzentempo"),
    ("Интервал", "Interval", "Intervall"),
    ("Пиковый KPS рассчитан по секундным интервалам.", "Peak KPS is calculated in one-second intervals.", "Maximale KPS wird in Sekundenintervallen berechnet."),
    ("Все жанры", "All genres", "Alle Genres"),
    ("Статус карты", "Map status", "Kartenstatus"),
    ("Файлы и каталог", "Files and catalog", "Dateien und Katalog"),
    ("Все статусы", "All statuses", "Alle Status"),
    ("По умолчанию", "Default", "Standard"),
    ("Цвет оформления", "Theme color", "Designfarbe"),
    ("Тема", "Theme", "Design"),
    ("Своя палитра", "Custom palette", "Eigene Palette"),
    ("Аниме", "Anime", "Anime"),
    ("Электронная", "Electronic", "Elektronisch"),
    ("Рок", "Rock", "Rock"),
    ("Поп", "Pop", "Pop"),
    ("Видеоигры", "Video games", "Videospiele"),
    ("Метал", "Metal", "Metal"),
    ("Хип-хоп", "Hip-hop", "Hip-Hop"),
    ("Классическая", "Classical", "Klassik"),
    ("Фолк", "Folk", "Folk"),
    ("Джаз", "Jazz", "Jazz"),
    ("Мемы и юмор", "Novelty and memes", "Humor und Memes"),
    ("Другое", "Other", "Sonstige"),
    ("Не удалось запустить сетевой запрос", "Could not start network request", "Netzwerkanfrage konnte nicht gestartet werden"),
    ("Каталог карт недоступен. Проверьте интернет и повторите поиск. Можно вставить ссылку на карту.", "Beatmap catalog unavailable. Check your connection and retry. You can also paste a beatmap link.", "Beatmap-Katalog nicht verfügbar. Prüfe die Verbindung und versuche es erneut. Ein Beatmap-Link kann ebenfalls eingefügt werden."),
    ("Некорректный ответ каталога карт", "Invalid beatmap catalog response", "Ungültige Beatmap-Katalogantwort"),
    ("Некорректный ответ поиска карт", "Invalid beatmap search response", "Ungültige Beatmap-Suchantwort"),
    ("Некорректный ответ случайной подборки", "Invalid random selection response", "Ungültige Antwort der Zufallsauswahl"),
    ("Windows не удалось обработать данные авторизации", "Windows could not process authorization data", "Windows konnte die Autorisierungsdaten nicht verarbeiten"),
    ("Ошибка сохранения аккаунта", "Error saving account", "Fehler beim Speichern des Kontos"),
    ("Не удалось сохранить аккаунт", "Could not save account", "Konto konnte nicht gespeichert werden"),
    ("Не удалось удалить сохранённый вход", "Could not remove saved sign-in", "Gespeicherte Anmeldung konnte nicht entfernt werden"),
    ("Не удалось подготовить запрос", "Could not prepare request", "Anfrage konnte nicht vorbereitet werden"),
    ("Ошибка подключения к osu!", "Error connecting to osu!", "Fehler beim Verbinden mit osu!"),
    ("osu! отклонил запрос или недоступен. Проверьте подключение и настройки OAuth.", "osu! rejected the request or is unavailable. Check your connection and OAuth settings.", "osu! hat die Anfrage abgelehnt oder ist nicht verfügbar. Prüfe Verbindung und OAuth-Einstellungen."),
    ("Не удалось получить токен osu!", "Could not obtain osu! token", "osu!-Token konnte nicht abgerufen werden"),
    ("Некорректный токен osu!", "Invalid osu! token", "Ungültiger osu!-Token"),
    ("Не удалось получить профиль osu!", "Could not retrieve osu! profile", "osu!-Profil konnte nicht abgerufen werden"),
    ("Нет сохранённого входа", "No saved sign-in", "Keine gespeicherte Anmeldung"),
    ("Сохранённый вход повреждён", "Saved sign-in is corrupted", "Gespeicherte Anmeldung beschädigt"),
    ("Вход в osu! отменён", "osu! sign-in cancelled", "osu!-Anmeldung abgebrochen"),
    ("<h2>OsuGlass</h2><p>Вернитесь в приложение для завершения входа.</p>", "<h2>OsuGlass</h2><p>Return to the application to finish signing in.</p>", "<h2>OsuGlass</h2><p>Kehre zur Anwendung zurück, um die Anmeldung abzuschließen.</p>"),
    ("<h2>OsuGlass</h2><p>Некорректный запрос.</p>", "<h2>OsuGlass</h2><p>Invalid request.</p>", "<h2>OsuGlass</h2><p>Ungültige Anfrage.</p>"),
    ("Порт входа 48152 занят. Закройте другой экземпляр OsuGlass.", "Sign-in port 48152 is busy. Close the other OsuGlass instance.", "Anmeldeport 48152 ist belegt. Schließe die andere OsuGlass-Instanz."),
    ("Не удалось подготовить вход", "Could not prepare sign-in", "Anmeldung konnte nicht vorbereitet werden"),
    ("Не удалось подготовить безопасный вход", "Could not prepare secure sign-in", "Sichere Anmeldung konnte nicht vorbereitet werden"),
    ("Не удалось открыть окно входа osu!", "Could not open osu! sign-in window", "osu!-Anmeldefenster konnte nicht geöffnet werden"),
    ("Время ожидания входа истекло. Повторите попытку.", "Sign-in timed out. Please try again.", "Anmeldung abgelaufen. Versuche es erneut."),
    ("Ошибка локального входа", "Local sign-in error", "Lokaler Anmeldefehler"),
    ("Слишком большая строка повтора", "Replay string too large", "Replay-Zeichenfolge zu groß"),
    ("Повреждённый повтор", "Corrupted replay", "Beschädigtes Replay"),
    ("Неизвестная строка повтора", "Unknown replay string", "Unbekannte Replay-Zeichenfolge"),
    ("Поддерживается osu!standard", "osu!standard is supported", "osu!standard wird unterstützt"),
    ("Повтор не содержит кадров", "Replay contains no frames", "Replay enthält keine Frames"),
    ("Нужна карта osu!standard", "An osu!standard beatmap is required", "Eine osu!standard-Beatmap ist erforderlich"),
    ("Не удалось однозначно найти локальную карту", "Could not uniquely identify local beatmap", "Lokale Beatmap konnte nicht eindeutig gefunden werden"),
    ("Недостаточно нажатий для синхронизации", "Insufficient key presses for synchronization", "Zu wenige Tastendrücke zur Synchronisierung"),
    ("Не удалось надёжно синхронизировать запись", "Could not reliably synchronize recording", "Aufnahme konnte nicht zuverlässig synchronisiert werden"),
    ("Карта не соответствует повтору", "Beatmap does not match replay", "Beatmap passt nicht zum Replay"),
    ("Модификаторы автоматического ввода пока не поддерживаются", "Automatic-input mods are not supported yet", "Mods mit automatischer Eingabe werden noch nicht unterstützt"),
    ("Нет нажатия в окне попадания", "No press within hit window", "Kein Tastendruck im Trefferfenster"),
    ("Курсор вне радиуса (оценка)", "Cursor outside radius (estimated)", "Cursor außerhalb des Radius (geschätzt)"),
    ("Исходный повтор не найден", "Original replay not found", "Original-Replay nicht gefunden"),
    ("Нет заголовка", "No title", "Kein Titel"),
    ("файл слишком короткий для ZIP-архива", "file is too short for a ZIP archive", "Datei ist zu kurz für ein ZIP-Archiv"),
    ("архив превышает допустимый размер 512 МБ", "archive exceeds the 512 MB limit", "Archiv überschreitet das Limit von 512 MB"),
    ("файл не является ZIP-архивом (возможно, вместо карты получена веб-страница или ошибка сервера)", "file is not a ZIP archive (possibly a web page or server error instead of a beatmap)", "Datei ist kein ZIP-Archiv (möglicherweise Webseite oder Serverfehler statt Beatmap)"),
    ("не найден корректный конец ZIP-каталога (архив загружен не полностью)", "valid end of ZIP directory not found (archive is incomplete)", "Gültiges ZIP-Verzeichnisende fehlt (Archiv unvollständig)"),
    ("многотомные ZIP-архивы не поддерживаются", "multi-volume ZIP archives are unsupported", "Mehrteilige ZIP-Archive werden nicht unterstützt"),
    ("архив пуст", "archive is empty", "Archiv ist leer"),
    ("ZIP64-архивы не поддерживаются", "ZIP64 archives are unsupported", "ZIP64-Archive werden nicht unterstützt"),
    ("слишком большой центральный каталог архива", "archive central directory is too large", "Zentrales Archivverzeichnis ist zu groß"),
    ("центральный каталог выходит за границы файла", "central directory extends beyond file bounds", "Zentrales Verzeichnis liegt außerhalb der Dateigrenzen"),
    ("повреждена запись центрального каталога", "central directory entry is corrupted", "Eintrag im zentralen Verzeichnis ist beschädigt"),
    ("запись центрального каталога обрезана", "central directory entry is truncated", "Eintrag im zentralen Verzeichnis ist abgeschnitten"),
    ("архив защищён паролем", "archive is password protected", "Archiv ist passwortgeschützt"),
    ("архив содержит недопустимый путь внутри", "archive contains an invalid internal path", "Archiv enthält einen ungültigen internen Pfad"),
    ("архив использует неподдерживаемый способ сжатия", "archive uses an unsupported compression method", "Archiv verwendet eine nicht unterstützte Kompressionsmethode"),
    ("распакованный размер архива слишком велик", "uncompressed archive size is too large", "Entpackte Archivgröße ist zu groß"),
    ("заголовок файла внутри архива выходит за границы", "internal file header extends beyond bounds", "Interner Dateikopf liegt außerhalb der Grenzen"),
    ("повреждён локальный заголовок файла внутри архива", "internal local file header is corrupted", "Lokaler Dateikopf im Archiv ist beschädigt"),
    ("способ сжатия файла не совпадает с каталогом", "file compression method does not match directory", "Kompressionsmethode stimmt nicht mit dem Verzeichnis überein"),
    ("размеры или контрольная сумма файла не совпадают с каталогом", "file sizes or checksum do not match directory", "Dateigrößen oder Prüfsumme stimmen nicht mit dem Verzeichnis überein"),
    ("данные файла выходят за границы архива", "file data extends beyond bounds", "Dateidaten liegen außerhalb der Grenzen"),
    ("размер несжатого файла не совпадает с каталогом", "uncompressed file size does not match directory", "Entpackte Dateigröße stimmt nicht mit dem Verzeichnis überein"),
    ("повреждены сжатые данные файла внутри архива", "compressed file data inside archive is corrupted", "Komprimierte Dateidaten im Archiv sind beschädigt"),
    ("распакованный файл больше заявленного размера", "uncompressed file is larger than declared", "Entpackte Datei ist größer als angegeben"),
    ("файл внутри архива обрезан", "file inside archive is truncated", "Datei im Archiv ist abgeschnitten"),
    ("контрольная сумма файла внутри архива не совпадает", "internal file checksum mismatch", "Prüfsumme der Datei im Archiv stimmt nicht überein"),
    ("размер центрального каталога не совпадает с записями", "central directory size does not match entries", "Größe des zentralen Verzeichnisses stimmt nicht mit den Einträgen überein"),
    ("в архиве нет ни одного файла сложности .osu", "archive contains no .osu difficulty files", "Archiv enthält keine .osu-Schwierigkeitsdatei"),
    ("Загрузка отменена.", "Download cancelled.", "Download abgebrochen."),
    ("Не удалось запустить сетевой запрос (curl.exe).", "Could not start network request (curl.exe).", "Netzwerkanfrage konnte nicht gestartet werden (curl.exe)."),
    ("Источник временно ограничил частоту загрузок (HTTP 429). Повторите попытку позже.", "Source is temporarily rate-limiting downloads (HTTP 429). Please try again later.", "Quelle begrenzt Downloads vorübergehend (HTTP 429). Versuche es später erneut."),
    ("Карта недоступна для прямого скачивания: файл не найден ни в одном разрешённом источнике (HTTP 404).", "Beatmap unavailable for direct download: file not found at any permitted source (HTTP 404).", "Beatmap nicht für den Direktdownload verfügbar: Datei bei keiner zulässigen Quelle gefunden (HTTP 404)."),
    ("Источник временно ограничил загрузки (HTTP 429). Повторите попытку позже.", "Source is temporarily limiting downloads (HTTP 429). Please try again later.", "Quelle begrenzt Downloads vorübergehend (HTTP 429). Versuche es später erneut."),
    ("Зеркало карт временно недоступно (HTTP 503). Повторите попытку позже.", "Beatmap mirror temporarily unavailable (HTTP 503). Please try again later.", "Beatmap-Mirror vorübergehend nicht verfügbar (HTTP 503). Versuche es später erneut."),
    ("Источник отклонил загрузку карты (HTTP 403).", "Source rejected beatmap download (HTTP 403).", "Quelle hat den Beatmap-Download abgelehnt (HTTP 403)."),
    ("Превышено время ожидания загрузки. Проверьте подключение и повторите попытку.", "Download timed out. Check your connection and try again.", "Download-Zeitüberschreitung. Prüfe die Verbindung und versuche es erneut."),
    ("Файл карты превышает допустимый размер 512 МБ.", "Beatmap file exceeds the 512 MB limit.", "Beatmap-Datei überschreitet das Limit von 512 MB."),
    ("нет", "none", "keine"),
    ("Некорректный адрес превью.", "Invalid preview URL.", "Ungültige Vorschau-URL."),
    ("Не удалось подготовить файл превью. Попробуйте ещё раз.", "Could not prepare preview file. Please try again.", "Vorschaudatei konnte nicht vorbereitet werden. Versuche es erneut."),
    ("Превью для этой карты недоступно.", "Preview unavailable for this beatmap.", "Vorschau für diese Beatmap nicht verfügbar."),
    ("Сервис превью временно ограничил запросы. Повторите чуть позже.", "Preview service is temporarily rate-limiting requests. Try again shortly.", "Vorschaudienst begrenzt Anfragen vorübergehend. Versuche es gleich erneut."),
    ("Сервис превью вернул повреждённый аудиофайл.", "Preview service returned a corrupted audio file.", "Vorschaudienst lieferte eine beschädigte Audiodatei."),
    ("Не удалось загрузить превью. Проверьте подключение к интернету и повторите попытку.", "Could not load preview. Check your connection and try again.", "Vorschau konnte nicht geladen werden. Prüfe die Verbindung und versuche es erneut."),
    ("Некорректный формат аудио превью.", "Invalid preview audio format.", "Ungültiges Audioformat der Vorschau."),
    ("Превью слишком длинное.", "Preview is too long.", "Vorschau ist zu lang."),
    ("Превью не содержит звука.", "Preview contains no audio.", "Vorschau enthält keinen Ton."),
    ("нулевой размер буфера устройства вывода", "output device buffer size is zero", "Puffergröße des Ausgabegeräts ist null"),
    ("Язык", "Language", "Sprache"),
    ("Детали", "Details", "Details"),
];

type Translations = [&'static str; 3];

fn source() -> &'static HashMap<&'static str, Translations> {
    static LOOKUP: OnceLock<HashMap<&'static str, Translations>> = OnceLock::new();
    LOOKUP.get_or_init(|| {
        TEXT.iter()
            .map(|&(ru, en, de)| (ru, [en, ru, de]))
            .collect()
    })
}

pub fn translate(text: &str, language: Language) -> &str {
    source()
        .get(text)
        .map_or(text, |entry| entry[language as usize])
}

pub fn tr(text: &str) -> &str {
    translate(text, language())
}

/// Relocalize saved, already-translated static status messages.
pub fn display(text: &str) -> &str {
    static REVERSE: OnceLock<HashMap<&'static str, Translations>> = OnceLock::new();
    let reverse = REVERSE.get_or_init(|| {
        let mut map = HashMap::new();
        for &(ru, en, de) in TEXT {
            let item = [en, ru, de];
            for label in item {
                map.entry(label).or_insert(item);
            }
        }
        map
    });
    source()
        .get(text)
        .or_else(|| reverse.get(text))
        .map_or(text, |entry| entry[language() as usize])
}

pub fn replay_detail(text: &str) -> String {
    if let Some(value) = text
        .strip_prefix("Отклонение ")
        .and_then(|value| value.strip_suffix(" мс"))
    {
        return crate::loc_format!(
            "Отклонение {} мс",
            "Offset {} ms",
            "Abweichung {} ms",
            value
        );
    }
    if let Some(value) = text
        .strip_prefix("Ошибка ")
        .and_then(|value| value.strip_suffix(" px"))
    {
        return crate::loc_format!("Ошибка {} px", "Error {} px", "Fehler {} px", value);
    }
    display(text).to_owned()
}

#[macro_export]
macro_rules! loc_format {
    ($ru:literal, $en:literal, $de:literal $(, $($args:tt)*)?) => {
        match $crate::i18n::language() {
            $crate::i18n::Language::Russian => format!($ru $(, $($args)*)?),
            $crate::i18n::Language::English => format!($en $(, $($args)*)?),
            $crate::i18n::Language::German => format!($de $(, $($args)*)?),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_ui_strings_have_three_languages() {
        for &(ru, en, de) in TEXT {
            assert!(!ru.is_empty() && !en.is_empty() && !de.is_empty());
            assert_eq!(translate(ru, Language::English), en);
            assert_eq!(translate(ru, Language::Russian), ru);
            assert_eq!(translate(ru, Language::German), de);
        }
        assert_eq!(Language::default(), Language::English);
        assert_eq!(
            serde_json::from_str::<Language>("\"german\"").unwrap(),
            Language::German
        );
    }
}
