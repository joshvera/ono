# The local worker for `workerd serve`. build:local puts it beside the files that it embeds. See README.md.
#
#   workerd serve config.capnp -d state=<directory> [-s ipv4=127.0.0.1:<port> -s ipv6=[::1]:<port>]
using Workerd = import "/workerd/workerd.capnp";

const config :Workerd.Config = (
  services = [
    (name = "ono", worker = .ono),
    # The path comes from the command line, and must exist.
    (name = "state", disk = (writable = true)),
    # What a Worker reaches with fetch(). Nothing: this one needs no network.
    (name = "internet", network = (allow = [])),
  ],
  # Never another address than these two. Other machines come through a forward.
  # Both, because "localhost" is both, and some browsers try ::1 first. Any program could take the one that is left, and be this page.
  # workerd does not start unless it gets both.
  sockets = [
    (name = "ipv4", address = "127.0.0.1:47800", http = (), service = "ono"),
    (name = "ipv6", address = "[::1]:47800", http = (), service = "ono"),
  ],
);

const ono :Workerd.Worker = (
  modules = [ (name = "worker.js", esModule = embed "worker.js") ],
  # As in wrangler.jsonc.
  compatibilityDate = "2026-12-01",
  bindings = [
    (name = "ACCOUNTS", durableObjectNamespace = "Account"),
    (name = "ONO_ACCESS", fromEnvironment = "ONO_ACCESS"),
    (name = "ONO_PASSKEYS", fromEnvironment = "ONO_PASSKEYS"),
    (name = "WEB", json = embed "web.json"),
  ],
  # The unique key names the directory of the databases. With another one, all data would seem lost.
  durableObjectNamespaces = [ (className = "Account", uniqueKey = "ono-account", enableSql = true) ],
  durableObjectStorage = (localDisk = "state"),
);
