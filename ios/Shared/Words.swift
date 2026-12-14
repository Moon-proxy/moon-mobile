import Foundation

/// The few texts the Swift side draws itself, in the app's languages: the crash screen, the widget
/// and the widget's diagnostics. Everything else is the shared Kotlin code's (text/I18n.kt), whose
/// tables are the app's; these are kept here because the widget runs without the app.
///
/// The widget learns the app's language with the state the app leaves it; the app reads the
/// choice saved in its settings. Without either, the phone's language decides, as in the app.
/// The same file is compiled into the app and into the widget.
enum Words {
    /// The app's language: chosen in its settings, else the phone's.
    static var appLang: String {
        let chosen = UserDefaults(suiteName: "moonmobile_app")?.string(forKey: "lang") ?? ""
        return tables[chosen] != nil || chosen == "ru" ? chosen : phoneLang
    }

    /// The phone's language, as the app would speak it (I18n.fromSystem).
    static var phoneLang: String {
        let code = (Locale.preferredLanguages.first ?? "").lowercased()
        let base = String(code.split(whereSeparator: { $0 == "-" || $0 == "_" }).first ?? "")
        switch base {
        case "ru", "be", "kk", "ky", "tg": return "ru"
        case "uk": return "uk"
        case "es": return "es"
        default: return "en"
        }
    }

    /// [ru] in [lang], with each {n} replaced by args[n].
    static func t(_ ru: String, _ lang: String, _ args: String...) -> String {
        var text = tables[lang]?[ru] ?? ru
        for (at, value) in args.enumerated() {
            text = text.replacingOccurrences(of: "{\(at)}", with: value)
        }
        return text
    }

    private static let tables: [String: [String: String]] = [
        "en": [
            "MoonMobile закрылся с ошибкой": "MoonMobile closed with an error",
            "Нажми «Скопировать» и пришли текст, или сделай снимок экрана.": "Tap “Copy” and send the text, or take a screenshot.",
            "Скопировать": "Copy",
            "Продолжить": "Continue",
            "Позиции: есть ({0})": "Positions: open ({0})",
            "Позиций нет": "No positions",
            "Откройте приложение и подключитесь к ядрам": "Open the app and connect to the cores",
            "Нет подключения к ядрам": "Not connected to the cores",
            "Нет связи: {0}": "Offline: {0}",
            "Ядра {0}/{1}": "Cores {0}/{1}",
            "Ядра {0}/{1} на связи": "Cores {0}/{1} online",
            "Сделки за сутки: {0}": "Trades in 24 h: {0}",
            "Сделки: {0}": "Trades: {0}",
            "Ядра, позиции и сделки за сутки.": "Cores, positions and trades over 24 hours.",
            "передаётся через: {0}": "passed via: {0}",
            "ещё не передавались": "not passed yet",
            "общая папка App Group": "shared App Group folder",
            "связка ключей команды": "team keychain",
            "нет": "none",
            "App Group: есть": "App Group: yes",
            "App Group: подпись не выдала": "App Group: not granted by the signature",
            "App Group: недоступна": "App Group: unavailable",
            "команда {0}": "team {0}",
            "профиль подписи не найден": "signing profile not found",
        ],
        "es": [
            "MoonMobile закрылся с ошибкой": "MoonMobile se cerró con un error",
            "Нажми «Скопировать» и пришли текст, или сделай снимок экрана.": "Pulsa «Copiar» y envía el texto, o haz una captura de pantalla.",
            "Скопировать": "Copiar",
            "Продолжить": "Continuar",
            "Позиции: есть ({0})": "Posiciones: abiertas ({0})",
            "Позиций нет": "Sin posiciones",
            "Откройте приложение и подключитесь к ядрам": "Abre la app y conéctate a los núcleos",
            "Нет подключения к ядрам": "Sin conexión con los núcleos",
            "Нет связи: {0}": "Sin conexión: {0}",
            "Ядра {0}/{1}": "Núcleos {0}/{1}",
            "Ядра {0}/{1} на связи": "Núcleos {0}/{1} conectados",
            "Сделки за сутки: {0}": "Operaciones en 24 h: {0}",
            "Сделки: {0}": "Operaciones: {0}",
            "Ядра, позиции и сделки за сутки.": "Núcleos, posiciones y operaciones de las últimas 24 horas.",
            "передаётся через: {0}": "se pasa por: {0}",
            "ещё не передавались": "aún no se han pasado",
            "общая папка App Group": "carpeta compartida App Group",
            "связка ключей команды": "llavero del equipo",
            "нет": "ninguno",
            "App Group: есть": "App Group: sí",
            "App Group: подпись не выдала": "App Group: la firma no lo concedió",
            "App Group: недоступна": "App Group: no disponible",
            "команда {0}": "equipo {0}",
            "профиль подписи не найден": "no se encontró el perfil de firma",
        ],
        "uk": [
            "MoonMobile закрылся с ошибкой": "MoonMobile закрився з помилкою",
            "Нажми «Скопировать» и пришли текст, или сделай снимок экрана.": "Натисни «Скопіювати» і надішли текст або зроби знімок екрана.",
            "Скопировать": "Скопіювати",
            "Продолжить": "Продовжити",
            "Позиции: есть ({0})": "Позиції: є ({0})",
            "Позиций нет": "Позицій немає",
            "Откройте приложение и подключитесь к ядрам": "Відкрийте застосунок і підключіться до ядер",
            "Нет подключения к ядрам": "Немає підключення до ядер",
            "Нет связи: {0}": "Немає зв’язку: {0}",
            "Ядра {0}/{1}": "Ядра {0}/{1}",
            "Ядра {0}/{1} на связи": "Ядра {0}/{1} на зв’язку",
            "Сделки за сутки: {0}": "Угоди за добу: {0}",
            "Сделки: {0}": "Угоди: {0}",
            "Ядра, позиции и сделки за сутки.": "Ядра, позиції та угоди за добу.",
            "передаётся через: {0}": "передається через: {0}",
            "ещё не передавались": "ще не передавалися",
            "общая папка App Group": "спільна тека App Group",
            "связка ключей команды": "в’язка ключів команди",
            "нет": "немає",
            "App Group: есть": "App Group: є",
            "App Group: подпись не выдала": "App Group: підпис не надав",
            "App Group: недоступна": "App Group: недоступна",
            "команда {0}": "команда {0}",
            "профиль подписи не найден": "профіль підпису не знайдено",
        ],
    ]
}
