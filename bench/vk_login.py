"""Interactive VK test-account login; run in a local terminal, not an agent log."""

import argparse
import getpass
import logging
import winreg

from vkpymusic import TokenReceiver
from vkpymusic.client import KateMobileClient, VkMobileClient

CLIENTS = {"vk": VkMobileClient, "kate": KateMobileClient}


class SafeAuthLogger(logging.Logger):
    def error(self, msg, *args, **kwargs):
        if msg == "Login or password is invalid!":
            print("VK auth: invalid_client (server rejected credentials or client).")
        elif msg == "Password bruteforce attempt!":
            print("VK auth: rate limited or password_bruteforce_attempt.")


def auth_error(response):
    if isinstance(response, dict):
        code = response.get("error") or response.get("error_type")
        allowed = {"invalid_client", "need_validation", "need_captcha", "invalid_request", "password_bruteforce_attempt", "access_denied"}
        if code in allowed:
            print(f"VK auth error: {code}")
            return
    print("VK auth: unrecognised error; details suppressed to protect secrets.")


def main():
    parser = argparse.ArgumentParser(description="Local VK login for a separate test account.")
    parser.add_argument("--client", choices=sorted(CLIENTS), default="vk",
                        help="Emulated client: vk (VKAndroidApp) or kate (KateMobile)")
    args = parser.parse_args()
    print("Use a separate test account. Credentials are passed to vkpymusic.")
    login = input("VK login: ")
    password = getpass.getpass("VK password: ")
    logger = SafeAuthLogger("vk_bench_auth")
    logger.addHandler(logging.NullHandler())
    logger.propagate = False
    receiver = TokenReceiver(login, password, client=CLIENTS[args.client], logger=logger)
    del password
    try:
        ok = receiver.auth(on_critical_error=auth_error)
        if not ok:
            print("Authorization failed. No credentials saved.")
            return
        token = receiver.get_token()
        user_agent = receiver.client.user_agent
        if not token or not user_agent:
            print("Token or user agent missing. No credentials saved.")
            return
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment", 0, winreg.KEY_SET_VALUE) as key:
            winreg.SetValueEx(key, "VK_TOKEN", 0, winreg.REG_SZ, token)
            winreg.SetValueEx(key, "VK_UA", 0, winreg.REG_SZ, user_agent)
        print("VK_TOKEN and VK_UA saved as Windows user environment variables.")
        print("Restart Kilo/VS Code before running the benchmark.")
    except Exception:
        print("Authorization failed due to an error. No error details are displayed to protect credentials.")


if __name__ == "__main__":
    main()
