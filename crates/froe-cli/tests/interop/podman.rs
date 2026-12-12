//! The container harness: a volume and a Sling container, each of which
//! cleans itself up on drop, and the wait that proves one is serving.

use super::*;

/// The pull policy of every container started from the Sling image.
///
/// Podman's default pulls an image that is not present, so a store without
/// the pinned image would fetch it mid-run — and a digest that no longer
/// resolves, or a registry answering with something else under a tag, would
/// surface as a slow or confusing boot rather than as the missing
/// prerequisite it is. With `never`, a missing image fails the command at
/// once, naming the image; fetching it is a deliberate step taken before
/// the suite runs (`docs/interop.md`, and the workflow's own pull step).
pub(crate) const PULL_NEVER: &str = "--pull=never";

// ---------------------------------------------------------------------------
// Podman orchestration
// ---------------------------------------------------------------------------

/// Run a podman command, returning its exit status and both streams.
///
/// For a caller that decides what a failure means. `podman kill` on a
/// container that has already exited is the case this exists for: podman
/// reports it as its own usage error (125), and whether that is a fault
/// depends on *why* the container is gone, which only the caller knows.
pub(crate) fn podman_attempt(args: &[&str]) -> (bool, String, String) {
    let output = Command::new("podman")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|error| panic!("failed to spawn podman {args:?}: {error}"));
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Run a podman command; assert success and return stdout.
pub(crate) fn podman(args: &[&str]) -> String {
    let output = Command::new("podman")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|error| panic!("failed to spawn podman {args:?}: {error}"));
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "podman {args:?} exited with {status}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        status = output.status
    );
    stdout
}

/// How many times a container start waits for its port to come free.
const PORT_WAIT_ATTEMPTS: u32 = 12;

/// How long each of those waits is.
const PORT_WAIT: Duration = Duration::from_secs(5);

/// A podman volume that is removed on drop.
pub(crate) struct PodmanVolume {
    pub(crate) name: String,
}

impl PodmanVolume {
    pub(crate) fn new(name: &str) -> Self {
        // Remove any leftover volume from a previous run; ignore failure
        // because the volume may not exist.
        let _ = Command::new("podman").args(["volume", "rm", name]).output();
        podman(&["volume", "create", name]);
        Self {
            name: name.to_owned(),
        }
    }
}

impl Drop for PodmanVolume {
    fn drop(&mut self) {
        let _ = Command::new("podman")
            .args(["volume", "rm", &self.name])
            .output();
    }
}

/// A podman container that is stopped and removed on drop.
pub(crate) struct PodmanContainer {
    pub(crate) name: String,
}

/// The `OSGi` configuration that switches off Oak's `PropertyIndexCleaner`:
/// `LuceneIndexProviderService` registers no cleaner when
/// `propIndexCleanerIntervalInSecs` is 0 (the starter configures the
/// service nowhere, so the default 600 applies). The cleaner is a timer,
/// not a commit hook: every 600 s after activation it switches a hybrid
/// definition's synchronous `:property-index` bucket (`BucketSwitcher`:
/// `head`, `previous`, `asyncIndexedToTimeAtSwitch`) once the async lane
/// has moved. Whether that lands before a store is read depends only on
/// how long that Sling has been up, so a compared store would hold the
/// switch or not by the host's load.
pub(crate) const NO_PROPERTY_INDEX_CLEANER: &str = r#""org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexProviderService":{"propIndexCleanerIntervalInSecs":0}"#;

/// Where an extra feature file is mounted in the container.
const EXTRA_FEATURE: &str = "/opt/froe/extra.slingosgifeature";

/// The image's launch, with [`EXTRA_FEATURE`] appended to the starter's.
const LAUNCH_WITH_EXTRA_FEATURE: &str = r#"cd /opt/sling && \
features="$(find artifacts -name '*oak_tar.slingosgifeature'),$(find artifacts -name '*docker.slingosgifeature'),/opt/froe/extra.slingosgifeature" && \
export JAVA_OPTS="--add-opens java.base/java.lang=ALL-UNNAMED" && \
exec org.apache.sling.feature.launcher/bin/launcher -c artifacts \
  -CC "org.apache.sling.commons.log.LogManager=MERGE_LATEST" \
  -f "$features""#;

/// Writes a feature file holding `configurations` (JSON members) to
/// `path`, for [`PodmanContainer::run_detached_with_feature`].
pub(crate) fn write_feature(path: &Path, configurations: &str) {
    std::fs::write(
        path,
        format!(
            r#"{{"id":"org.apache.sling:froe-interop-extra:slingosgifeature:extra:1","configurations":{{{configurations}}}}}"#
        ),
    )
    .expect("write the extra feature");
}

impl PodmanContainer {
    /// Starts Sling on `port`, waiting out a port another process still
    /// holds.
    ///
    /// The suite's ports are fixed strings, so the container that had one
    /// a moment ago is usually its own predecessor: podman returns from
    /// `stop` before the rootless port forwarder has released the socket,
    /// and the next `run` fails with `Address already in use` — an exit
    /// status, not a Sling fault, and one that made a whole phase fail for
    /// a reason it had nothing to do with. Waiting is the right response;
    /// failing after the wait still names the port and whoever holds it.
    pub(crate) fn run_detached(name: &str, port: u16, volume: &str) -> Self {
        Self::start(name, port, volume, None)
    }

    /// [`Self::run_detached`], with the feature file `feature` (see
    /// [`write_feature`]) appended to the starter's features.
    pub(crate) fn run_detached_with_feature(
        name: &str,
        port: u16,
        volume: &str,
        feature: &Path,
    ) -> Self {
        Self::start(name, port, volume, Some(feature))
    }

    fn start(name: &str, port: u16, volume: &str, feature: Option<&Path>) -> Self {
        let port_arg = format!("{port}:8080");
        let volume_arg = format!("{volume}:/opt/sling/launcher");
        let image = sling_image();
        let mut arguments: Vec<String> = [
            "run",
            // A missing image fails instead of pulling: the run proves the
            // image the suite names, never whatever a registry hands out
            // (`PULL_NEVER`).
            PULL_NEVER,
            "-d",
            "--name",
            name,
            "-p",
            &port_arg,
            "-v",
            &volume_arg,
        ]
        .iter()
        .map(|argument| (*argument).to_owned())
        .collect();
        match feature {
            Some(feature) => arguments.extend([
                "-v".to_owned(),
                format!("{}:{EXTRA_FEATURE}:ro", feature.display()),
                "--entrypoint".to_owned(),
                "/bin/bash".to_owned(),
                image,
                "-c".to_owned(),
                LAUNCH_WITH_EXTRA_FEATURE.to_owned(),
            ]),
            None => arguments.push(image),
        }
        for attempt in 1..=PORT_WAIT_ATTEMPTS {
            let output = Command::new("podman")
                .args(&arguments)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .unwrap_or_else(|error| panic!("failed to spawn podman run: {error}"));
            if output.status.success() {
                return Self {
                    name: name.to_owned(),
                };
            }
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            assert!(
                stderr.contains("Address already in use"),
                "podman run for {name} exited with {status}\nstderr:\n{stderr}",
                status = output.status
            );
            eprintln!(
                "  port {port} is still held (attempt {attempt} of {PORT_WAIT_ATTEMPTS}), waiting"
            );
            // The failed `run` still created the container, and the name
            // is a fixed string: leaving it behind makes the next attempt
            // fail for a second reason.
            let _ = Command::new("podman").args(["rm", "-f", name]).output();
            std::thread::sleep(PORT_WAIT);
        }
        panic!("port {port} was still in use after {PORT_WAIT_ATTEMPTS} attempts");
    }

    pub(crate) fn stop(&self) {
        // A minute of grace, not podman's ten-second default: Oak's
        // shutdown hook has archives to close and an index to write, and a
        // host slower than the one this suite was tuned on can otherwise
        // see the JVM SIGKILLed mid-write — a torn store that then fails a
        // *later* phase, attributing the fault to the wrong operation.
        let _ = Command::new("podman")
            .args(["stop", "-t", "60", &self.name])
            .output();
        let _ = Command::new("podman").args(["rm", &self.name]).output();
    }

    /// Kills the JVM outright, the way an OOM kill or a yanked host does.
    ///
    /// [`Self::stop`] is graceful — SIGTERM with a grace period — and Oak's
    /// shutdown hook comfortably beats it, which is exactly the behaviour
    /// this must not have: a cleanly closed archive carries its index, and
    /// the condition under test never arises. The image's entrypoint `exec`s
    /// the JVM, so PID 1 in the container *is* Oak and the signal lands on
    /// it with no shell in between.
    pub(crate) fn kill_uncleanly(&self) {
        // A container that is *already* gone makes `kill` a usage error,
        // and the phase's own assertion below is the one that knows
        // whether that matters: it holds the JVM to having died on the
        // signal, and an exit code of anything else fails there with the
        // reason rather than here with podman's.
        let (killed, _, complaint) = podman_attempt(&["kill", "-s", "KILL", &self.name]);
        if !killed {
            eprintln!(
                "    the container was no longer running when the kill was sent; \
                 its exit code decides whether that is the same condition: {}",
                complaint.trim()
            );
        }
        // Reaping is not synchronous with the kill returning. The exit code
        // is the evidence that the JVM died on the signal rather than
        // exiting, so it is read before `Drop` removes the container.
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let status = podman(&[
                "inspect",
                "-f",
                "{{.State.Status}} {{.State.ExitCode}}",
                &self.name,
            ]);
            let status = status.trim();
            if let Some(code) = status.strip_prefix("exited ") {
                assert_eq!(
                    code, "137",
                    "the JVM must have died on SIGKILL (128 + 9), not exited on its own; \
                     a clean exit means Oak closed its archives and wrote their indexes, \
                     so the condition this phase exercises would not exist"
                );
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the container did not report an exit status after SIGKILL: {status}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for PodmanContainer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// [`wait_for_sling`], after waiting up to `console_wait` for the console
/// to answer at all. A phase's first boot installs all of Sling's content,
/// which on a host loaded by other suites outlasts the shared
/// [`SLING_BOOT_TIMEOUT`] (seen in the query engine phase, task 1369).
pub(crate) fn wait_for_sling_patiently(port: u16, container_name: &str, console_wait: Duration) {
    let deadline = Instant::now() + console_wait;
    while !console_answers(port) {
        assert!(
            Instant::now() < deadline,
            "Sling's console never answered at :{port} within {console_wait:?}"
        );
        std::thread::sleep(Duration::from_secs(5));
    }
    wait_for_sling(port, container_name);
}

/// Waits until `check` holds for `checks` consecutive polls five seconds
/// apart, within `wait`. Right after a restart Sling can report every
/// bundle active while a script's resource type does not yet resolve, and
/// Oak's lane services can come and go while it settles (task 1369).
pub(crate) fn wait_steadily(
    what: &str,
    checks: u32,
    wait: Duration,
    mut check: impl FnMut() -> bool,
) {
    let deadline = Instant::now() + wait;
    let mut answered = 0;
    while answered < checks {
        answered = if check() { answered + 1 } else { 0 };
        assert!(
            Instant::now() < deadline,
            "{what} did not answer steadily within {wait:?}"
        );
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// Whether Sling's bundle list answers 200.
fn console_answers(port: u16) -> bool {
    Command::new("curl")
        .args(["-s", "--max-time", "20", "-o", "/dev/null"])
        .args(["-w", "%{http_code}", "-u", "admin:admin"])
        .arg(format!(
            "http://localhost:{port}/system/console/bundles.json"
        ))
        .output()
        .is_ok_and(|output| output.stdout == b"200")
}

/// Wait for Sling to finish booting and report all bundles active.
pub(crate) fn wait_for_sling(port: u16, container_name: &str) {
    let deadline = Instant::now() + SLING_BOOT_TIMEOUT;
    loop {
        if Instant::now() > deadline {
            let logs = Command::new("podman")
                .args(["logs", container_name])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            panic!(
                "Sling did not come up at :{port} within {SLING_BOOT_TIMEOUT:?}\nlast logs:\n{logs}"
            );
        }

        // Bounded: a request that reaches the forwarded port while Sling is
        // still booting can be accepted and never answered, and an unbounded
        // curl then holds the readiness loop past its own deadline forever.
        let output = Command::new("curl")
            .args([
                "-s",
                "--max-time",
                "20",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "-u",
                "admin:admin",
                &format!("http://localhost:{port}/system/console/bundles.json"),
            ])
            .output();

        if let Ok(out) = output {
            let code = String::from_utf8_lossy(&out.stdout);
            if code.trim() == "200" {
                // Confirm all bundles are active (one fragment may stay resolved).
                let json = Command::new("curl")
                    .args([
                        "-s",
                        "--max-time",
                        "20",
                        "-u",
                        "admin:admin",
                        &format!("http://localhost:{port}/system/console/bundles.json"),
                    ])
                    .output()
                    .expect("curl bundles.json");
                let body = String::from_utf8_lossy(&json.stdout);
                // The "s" field is [total, active, active.fragments, ...].
                // Sling ships one fragment; ready when resolved count is 0.
                if let Some(resolved) = extract_bundle_count(&body, 3)
                    && resolved == 0
                    && serves_content(port)
                {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// Whether Sling's own servlet is serving the repository yet.
///
/// Every bundle being active is necessary and **not sufficient**: Felix
/// reports a bundle as active before its components have all registered, so
/// the console answers `200` while the `SlingMainServlet` is not yet mapped
/// and Jetty answers content requests with its own bare `404`. A run that
/// started posting there fails with `Error 404 Not Found` on an arbitrary
/// node — observed at `/content/interop/pages/page5` and, on another run, at
/// `/content/interop/throwaway/0/0/child3`, which is the same fault landing
/// at whichever post happened to be first.
///
/// So the probe asks the thing the suite is about to use: the repository
/// root, rendered by Sling. A `200` means the resolution chain that every
/// later post depends on is up.
fn serves_content(port: u16) -> bool {
    let output = Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "20",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "-u",
            "admin:admin",
            &format!("http://localhost:{port}/.json"),
        ])
        .output();
    output.is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() == "200")
}

/// Parse the Felix web console JSON to extract a count from the "s" array.
pub(crate) fn extract_bundle_count(json: &str, index: usize) -> Option<i64> {
    // The JSON has "s":[total, active, fragments, resolved, ...].
    // Rather than pull in a JSON dependency, find the array by key.
    let key = "\"s\":[";
    let pos = json.find(key)?;
    let rest = &json[pos + key.len()..];
    let end = rest.find(']')?;
    let numbers: Vec<i64> = rest[..end]
        .split(',')
        .map(|s| s.trim().parse().ok())
        .collect::<Option<Vec<i64>>>()?;
    numbers.get(index).copied()
}

// ---------------------------------------------------------------------------
// One-off containers
// ---------------------------------------------------------------------------

/// One bind mount of a one-off container.
pub(crate) struct Mount {
    /// The host path, which must exist: podman would otherwise create a
    /// directory owned by the container's user and the failure would look
    /// like a missing file rather than a wrong path.
    pub(crate) host: PathBuf,
    /// Where it appears inside the container.
    pub(crate) container: &'static str,
    /// Whether the container may write to it. Read-only is the default for
    /// a reason: the fixture every later phase reads is mounted here, and a
    /// judge that could write to it would make its own run a mutation.
    pub(crate) writable: bool,
}

impl Mount {
    pub(crate) fn read_only(host: impl Into<PathBuf>, container: &'static str) -> Self {
        Self {
            host: host.into(),
            container,
            writable: false,
        }
    }

    pub(crate) fn writable(host: impl Into<PathBuf>, container: &'static str) -> Self {
        Self {
            host: host.into(),
            container,
            writable: true,
        }
    }

    fn argument(&self) -> String {
        format!(
            "{}:{}:{}",
            self.host.display(),
            self.container,
            if self.writable { "rw" } else { "ro" }
        )
    }
}

/// A container that runs one command and is removed when it exits.
pub(crate) struct OneOffContainer {
    pub(crate) image: String,
    pub(crate) mounts: Vec<Mount>,
    pub(crate) entrypoint: &'static str,
}

/// Runs `container` with `arguments` and returns its output, without
/// asserting anything about the status — the caller decides what a failure
/// means, because half this suite's judge classes report their verdict
/// *through* a non-zero status.
///
/// The container runs as uid 0. Under rootless podman that is the invoking
/// user on the host, which is what lets the command write to a bind-mounted
/// host directory at all; as the image's own user it cannot, and the failure
/// arrives as an unreadable `error while writing X.class` rather than as a
/// permission problem.
pub(crate) fn run_one_off(container: &OneOffContainer, arguments: &[&str]) -> std::process::Output {
    // Podman's own ceiling, so a wedged JVM is reaped by podman rather than
    // leaving this process blocked on a pipe that never closes.
    let deadline = froe_timeout().as_secs().to_string();
    let mut command = Command::new("podman");
    command.args([
        "run",
        PULL_NEVER,
        "--rm",
        "--user",
        "0",
        "--timeout",
        &deadline,
    ]);
    command.args(["--entrypoint", container.entrypoint]);
    for mount in &container.mounts {
        assert!(
            mount.host.exists(),
            "the mount source {} does not exist; podman would create a \
             directory there and the failure would look like a missing file",
            mount.host.display()
        );
        command.args(["-v", &mount.argument()]);
    }
    command.arg(&container.image);
    command.args(arguments);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|error| panic!("failed to spawn podman run {arguments:?}: {error}"))
}
