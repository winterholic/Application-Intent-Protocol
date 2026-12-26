"""Fail-closed account activation mode interpretation for the FlaskBB UI."""

def can_use_account(raw_activated, setting_rows):
    """Return source-compatible account activity without rewriting raw state."""
    if raw_activated is True:
        return True
    if raw_activated is not False or not isinstance(setting_rows, (list, tuple)) or len(setting_rows) != 1:
        return False

    setting = setting_rows[0]
    if not isinstance(setting, dict):
        return False
    if setting.get("key") != "activate_account" or setting.get("value_type") != "boolean":
        return False

    return setting.get("value_json") == "false"
