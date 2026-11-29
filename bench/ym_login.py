"""Authorize Yandex Music locally using OAuth device flow."""

import logging
import winreg

from yandex_music import Client


def show_code(code):
    print("Open:", code.verification_url, flush=True)
    print("Enter code:", code.user_code, flush=True)


def main():
    logging.disable(logging.CRITICAL)
    try:
        token = Client().device_auth(on_code=show_code, timeout=180)
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment", 0, winreg.KEY_SET_VALUE) as key:
            winreg.SetValueEx(key, "YM_TOKEN", 0, winreg.REG_SZ, token.access_token)
        print("YM_TOKEN saved in Windows user environment. Restart Kilo/VS Code.")
    except Exception as exc:
        print("Authorization failed:", type(exc).__name__)


if __name__ == "__main__":
    main()
