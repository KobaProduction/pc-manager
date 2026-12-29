use domain::firmware::FirmwareIssue;

const WMI_UNAVAILABLE: (&str, &str) = (
    "WMI unavailable for BIOS access",
    "Нет доступа к BIOS через WMI",
);
const NO_PROVIDER: (&str, &str) = (
    "BIOS interface unavailable in WMI",
    "Интерфейс BIOS недоступен в WMI",
);
const WMI_READ_FAILED: (&str, &str) = (
    "WMI could not read BIOS settings",
    "Не удалось прочитать параметры BIOS через WMI",
);
const SERVICE_DENIED: (&str, &str) = (
    "Service denied BIOS access",
    "Служба не разрешила доступ к BIOS",
);

pub(crate) fn labels(issue: FirmwareIssue) -> (&'static str, &'static str) {
    match issue {
        FirmwareIssue::WmiUnavailable => WMI_UNAVAILABLE,
        FirmwareIssue::WmiDenied => ("WMI denied BIOS access", "WMI запретила доступ к BIOS"),
        FirmwareIssue::WmiTimedOut => ("WMI request timed out", "WMI не ответила вовремя"),
        FirmwareIssue::ProviderUnavailable => NO_PROVIDER,
        FirmwareIssue::WmiReadFailed => WMI_READ_FAILED,
        FirmwareIssue::ServiceTimedOut => {
            ("BIOS read timed out", "Истекло время ожидания данных BIOS")
        }
        FirmwareIssue::ServiceDenied => SERVICE_DENIED,
        other => policy_labels(other),
    }
}

fn policy_labels(issue: FirmwareIssue) -> (&'static str, &'static str) {
    match issue {
        FirmwareIssue::WriteDenied => WRITE_DENIED,
        FirmwareIssue::WritePending => WRITE_PENDING,
        FirmwareIssue::ChargePolicyMissing => CHARGE_POLICY_MISSING,
        FirmwareIssue::ChargePolicyUnreadable => CHARGE_POLICY_UNREADABLE,
        FirmwareIssue::ChargePolicyMismatch => CHARGE_POLICY_MISMATCH,
        FirmwareIssue::ChargingPastLimit => (
            "Charging continues despite the 80% limit.",
            "Зарядка продолжается при включённом ограничении 80%.",
        ),
        _ => (
            "Could not read BIOS settings",
            "Не удалось прочитать параметры BIOS",
        ),
    }
}

const WRITE_DENIED: (&str, &str) = (
    "BIOS is read-only. The service could not verify the active session.",
    "BIOS доступен только для чтения. Служба не подтвердила активный сеанс.",
);
const WRITE_PENDING: (&str, &str) = (
    "Previous BIOS write unconfirmed. Further writes are blocked.",
    "BIOS не подтвердил прошлую запись. Новые изменения заблокированы.",
);
const CHARGE_POLICY_MISSING: (&str, &str) = (
    "Saved charge limit missing. Select a limit again.",
    "Сохранённый порог заряда потерян. Выберите порог заново.",
);
const CHARGE_POLICY_UNREADABLE: (&str, &str) = (
    "Service cannot read the charge policy. BIOS changes are blocked.",
    "Служба не может прочитать настройки заряда. Запись в BIOS заблокирована.",
);
const CHARGE_POLICY_MISMATCH: (&str, &str) = (
    "The BIOS charge limit differs from the saved limit.",
    "Порог заряда в BIOS отличается от сохранённого.",
);
