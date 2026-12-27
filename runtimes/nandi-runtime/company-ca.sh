#!/bin/sh
# Runs the command it is given, after joining the company CA (when Nandi
# mounted one for the package registries) with the system bundle into the
# home tmpfs. Nandi sets SSL_CERT_FILE, REQUESTS_CA_BUNDLE, CURL_CA_BUNDLE,
# PIP_CERT and GIT_SSL_CAINFO to the joined file itself. The same file is in
# runtimes/nandi-runtime, nandi-connectors and nandi-harness.
CA=/etc/nandi/company-ca.pem
if [ -r "$CA" ]; then
  BUNDLE="$HOME/.nandi/ca-bundle.pem"
  if mkdir -p "$HOME/.nandi" && { cat /etc/ssl/certs/ca-certificates.crt; echo; cat "$CA"; } > "$BUNDLE"; then
    :
  else
    echo "nandi: could not join the company CA with the system certificates" >&2
  fi
fi
exec "$@"
