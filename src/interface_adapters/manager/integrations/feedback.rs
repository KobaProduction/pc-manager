use super::Locale;
const MESSAGES: &[(&str, &str, &str)] = &[
    (
        "home-limit",
        "Connection limit reached. Revoke a connection first.",
        "Достигнут лимит подключений. Отзовите одно из них.",
    ),
    (
        "invalid-port",
        "Enter a port between 1024 and 65535.",
        "Укажите порт от 1024 до 65535.",
    ),
    (
        "shared-port",
        "The other integration uses this port.",
        "Этот порт занят другой интеграцией.",
    ),
    (
        "anonymous-requires-local",
        "Select Bearer token before enabling network access.",
        "Выберите Bearer token для доступа из сети.",
    ),
    (
        "pairing-closed",
        "Pairing is unavailable.",
        "Подключение пока недоступно.",
    ),
    (
        "missing-connection",
        "This connection no longer exists.",
        "Этого подключения больше нет.",
    ),
    (
        "invalid-connection",
        "Could not create a connection. Check its name and the number of existing connections.",
        "Не удалось создать подключение. Проверьте название и количество подключений.",
    ),
    (
        "unavailable",
        "The session did not respond. Try again when it is available.",
        "Сеанс не ответил. Повторите попытку, когда соединение восстановится.",
    ),
];

pub(super) fn admin_error(locale: Locale, error: &str) -> &'static str {
    let key = if error == "tls-unavailable" {
        "pairing-closed"
    } else {
        error
    };
    match MESSAGES.iter().find(|(code, _, _)| *code == key) {
        Some((_, en, ru)) => locale.text(en, ru),
        _ => locale.text(
            "Could not apply the change.",
            "Не удалось применить изменение.",
        ),
    }
}
