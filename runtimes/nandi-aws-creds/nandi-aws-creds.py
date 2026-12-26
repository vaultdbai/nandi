"""AWS credential_process helper for Nandi agent containers.

The AWS SDKs and CLI run this when they need keys. It asks Nandi on the host
(`$NANDI_AWS_PROXY/credentials`) for short-lived keys scoped to this agent's AWS
grants, and prints them as credential_process JSON. Nothing is stored here.

Standard library only; it talks to Nandi directly, never through a proxy.
Exit 0 with the JSON on stdout, or exit 1 with the reason on stderr.
"""

import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request

TIMEOUT_SECONDS = 30


def fail(message):
    sys.stderr.write("nandi-aws-creds: " + message + "\n")
    sys.exit(1)


def main():
    base = os.environ.get("NANDI_AWS_PROXY", "")
    token = os.environ.get("NANDI_LLM_PROXY_TOKEN", "")
    agent = os.environ.get("NANDI_AGENT_ID", "")
    if not base or not token:
        fail("NANDI_AWS_PROXY and NANDI_LLM_PROXY_TOKEN are not set; this only works in a Nandi agent's container")

    url = base.rstrip("/") + "/credentials"
    if agent:
        url += "?" + urllib.parse.urlencode({"agent": agent})
    request = urllib.request.Request(
        url,
        headers={"Authorization": "Bearer " + token, "Accept": "application/json"},
    )
    # Nandi is on the agents' own network: never through HTTP(S)_PROXY
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(request, timeout=TIMEOUT_SECONDS) as response:
            status, body = response.status, response.read()
    except urllib.error.HTTPError as error:
        status, body = error.code, error.read()
    except (urllib.error.URLError, OSError) as error:
        fail("could not reach Nandi: %s" % (getattr(error, "reason", None) or error))

    try:
        document = json.loads(body.decode("utf-8"))
    except ValueError:
        fail("Nandi answered with something that is not JSON (HTTP %d)" % status)

    if status != 200:
        message = document.get("error") if isinstance(document, dict) else None
        fail(str(message) if message else "Nandi refused the request (HTTP %d)" % status)
    if not isinstance(document, dict) or document.get("Version") != 1:
        fail("Nandi answered with credentials in a format this helper does not know")

    sys.stdout.write(body.decode("utf-8").strip() + "\n")


if __name__ == "__main__":
    main()
