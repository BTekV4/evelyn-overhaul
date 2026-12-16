(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const appWindow = window.__TAURI__.window.getCurrentWindow();

  const $ = (id) => document.getElementById(id);
  const TABS = ["install", "overview", "settings"];
  let currentTab = "install";
  let currentStatus = null;
  let toastTimer = null;
  let bannerTimer = null;

  // Build Vice City silhouette skyline
  (function buildSkyline() {
    const svg = $("skyline");
    const heights = [65, 110, 82, 145, 95, 185, 120, 75, 160, 210, 140, 95, 175, 125, 85, 195, 130, 100, 155, 88, 120, 70];
    let x = 0;
    const w = 1600 / heights.length;
    let html = "";
    heights.forEach((h, i) => {
      const bw = w + 2;
      const y = 300 - h;
      html += `<rect x="${x.toFixed(1)}" y="${y}" width="${bw.toFixed(1)}" height="${h}" fill="#140622"/>`;
      if (i % 3 === 0) {
        html += `<rect x="${(x + bw * 0.35).toFixed(1)}" y="${y - 18}" width="4" height="18" fill="#140622"/>`;
      }
      x += w;
    });
    svg.innerHTML = html;
  })();

  function setTab(name) {
    currentTab = name;
    document.querySelectorAll("#tabs button[data-tab]").forEach((b) => {
      b.classList.toggle("active", b.dataset.tab === name);
    });
    document.querySelectorAll("section.page").forEach((p) => {
      p.classList.toggle("active", p.id === `page-${name}`);
    });
  }

  function toast(msg, isInfo = false) {
    const el = $("toast");
    el.textContent = msg;
    el.className = isInfo ? "toast info" : "toast";
    el.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { el.hidden = true; }, 5500);
  }

  function showBanner(title, sub, isFail = false) {
    const b = $("banner");
    const bt = $("banner-title");
    bt.textContent = title;
    bt.className = isFail ? "b-title fail" : "b-title";
    $("banner-sub").textContent = sub;
    b.hidden = false;
    clearTimeout(bannerTimer);
    bannerTimer = setTimeout(() => { b.hidden = true; }, 3200);
  }

  function confirmModal(title, text, logText = null, showCancel = true) {
    return new Promise((resolve) => {
      const m = $("modal");
      $("modal-title").textContent = title;
      $("modal-text").textContent = text;
      const logEl = $("modal-log");
      if (logText) {
        logEl.textContent = logText;
        logEl.hidden = false;
      } else {
        logEl.hidden = true;
      }
      const noBtn = $("modal-no");
      noBtn.hidden = !showCancel;
      m.hidden = false;

      const cleanup = (val) => {
        m.hidden = true;
        $("modal-yes").onclick = null;
        noBtn.onclick = null;
        resolve(val);
      };
      $("modal-yes").onclick = () => cleanup(true);
      noBtn.onclick = () => cleanup(false);
    });
  }

  function setVal(id, text, cls) {
    const el = $(id);
    el.textContent = text;
    el.className = `val ${cls || ""}`;
  }

  function render(st) {
    currentStatus = st;

    // Header chip
    const chip = $("chip");
    if (st.busy) {
      chip.textContent = "Working...";
      chip.className = "chip warn";
    } else if (st.game_running) {
      chip.textContent = "Game / Emulator Running";
      chip.className = "chip warn";
    } else if (st.ready_to_play) {
      chip.textContent = `Ready (${st.launcher_kind.toUpperCase()})`;
      chip.className = "chip ok";
    } else {
      chip.textContent = "Setup Required";
      chip.className = "chip bad";
    }

    // Conflict warning banner
    const notice = $("conflict-notice");
    if (st.conflicting_dlls && st.conflicting_dlls.length > 0) {
      $("conflict-text").textContent =
        `COMPATIBILITY WARNING: Found other mod DLL(s) in mods\\ (${st.conflicting_dlls.join(", ")}). ` +
        `Mandy Overhaul is NOT compatible with BBC Mods or other gameplay/wardrobe DLLs — use a dedicated standalone VODKA or LARP copy!`;
      notice.hidden = false;
    } else {
      notice.hidden = true;
    }

    // Step 1: stock game + Mirror location
    $("stock-path").textContent = st.stock_game_dir || "Not selected yet";
    $("install-mirror-path").textContent = st.mirror_game_dir || "Auto-placed beside stock game";
    $("btn-open-mirror-1").disabled = !st.mirror_exists;
    const s1State = $("stock-state");
    if (st.stock_valid) {
      s1State.textContent = "Found game_scarlett_master.exe (read-only source)";
      s1State.className = "state ok";
      $("step1").classList.add("done");
    } else if (st.stock_game_dir) {
      s1State.textContent = "Missing game_scarlett_master.exe in this folder";
      s1State.className = "state bad";
      $("step1").classList.remove("done");
    } else {
      s1State.textContent = "Pick the folder containing your unmodified the Xbox title files";
      s1State.className = "state warn";
      $("step1").classList.remove("done");
    }

    // Step 2: VODKA / LARP
    $("launcher-path").textContent = st.launcher_dir || "Not selected yet";
    const s2State = $("launcher-state");
    if (st.launcher_kind === "vodka") {
      s2State.textContent = "Detected VODKA (Primary / Recommended)";
      s2State.className = "state ok";
      $("step2").classList.add("done");
    } else if (st.launcher_kind === "larp") {
      s2State.textContent = "Detected LARP (Supported)";
      s2State.className = "state ok";
      $("step2").classList.add("done");
    } else if (st.launcher_dir) {
      s2State.textContent = "No vodka.exe or larp.exe found in this folder";
      s2State.className = "state bad";
      $("step2").classList.remove("done");
    } else {
      s2State.textContent = "Pick your dedicated VODKA (or LARP) folder";
      s2State.className = "state warn";
      $("step2").classList.remove("done");
    }

    // Step 3: Install
    $("chk-voice").checked = !!st.include_voice;
    $("chk-voice").disabled = st.busy;
    const canInstall = !st.busy && !st.game_running && st.stock_valid && st.launcher_kind !== "none";
    const btnInst = $("btn-install");
    btnInst.disabled = !canInstall;
    btnInst.textContent = st.ready_to_play ? "Update / Repair" : "Install";
    $("btn-offline").disabled = !canInstall;
    $("btn-verify").disabled = st.busy || !st.mirror_exists;
    $("btn-verify-2").disabled = st.busy || !st.mirror_exists;
    $("btn-check-upd").disabled = st.busy;

    const iState = $("install-state");
    if (st.ready_to_play) {
      if (st.voice_pack_detected === "stock") {
        iState.textContent = "story000.rpf is still unpatched stock — click Update / Repair to rebuild RPF archives.";
        iState.className = "state bad";
        $("step3").classList.remove("done");
      } else if (st.include_voice && st.voice_pack_detected !== "voice") {
        iState.textContent = "Installed in Lite Mode (no AI Voice Pack) — click Update / Repair to install Full AI Voice Pack.";
        iState.className = "state warn";
        $("step3").classList.add("done");
      } else {
        const modeLabel = st.voice_pack_detected === "voice" ? "Full (+AI Voice Pack Verified)" : "Installed (Lite Mode)";
        iState.textContent = `${modeLabel} ${st.installed_tag ? `(${st.installed_tag})` : ""} — Ready to play!`;
        iState.className = "state ok";
        $("step3").classList.add("done");
      }
    } else if (!st.mirror_same_drive && !st.allow_full_copy) {
      iState.textContent = "Mirror folder is on a different drive than stock game — change Mirror in Settings to the same drive.";
      iState.className = "state bad";
      $("step3").classList.remove("done");
    } else {
      iState.textContent = canInstall
        ? "Ready to install into isolated mirror."
        : "Complete Steps 1 and 2 above to enable Install.";
      iState.className = canInstall ? "state warn" : "state";
      $("step3").classList.remove("done");
    }

    // Overview tab
    setVal("ov-stock", st.stock_valid ? "Valid" : "Missing", st.stock_valid ? "ok" : "bad");
    setVal("ov-mirror", st.mirror_exists ? "Ready" : "Not Built", st.mirror_exists ? "ok" : "warn");
    setVal("ov-ttpf", `${st.ttpf_present_count} / 6`, st.ttpf_present_count === 6 ? "ok" : "warn");
    setVal("ov-rpf", `${st.rpf_present_count} / 3`, st.rpf_present_count === 3 ? "ok" : "warn");
    setVal("ov-dll", st.dll_installed ? "Installed" : "Missing", st.dll_installed ? "ok" : "bad");
    setVal("ov-loader", st.loader_installed ? "Installed" : "Missing", st.loader_installed ? "ok" : "bad");
    setVal(
      "ov-vcfg",
      st.launcher_kind === "vodka"
        ? (st.vodka_config_points_mirror ? "Linked (VODKA)" : "Not Linked")
        : st.launcher_kind === "larp"
          ? (st.vodka_config_points_mirror ? "Linked (game-dir.txt)" : "Not Linked")
          : "—",
      st.vodka_config_points_mirror ? "ok" : "warn"
    );
    setVal("ov-ver", st.installed_tag || "Not installed", st.installed_tag ? "ok" : "warn");
    if (st.voice_pack_detected === "voice") {
      setVal("ov-voice", "Full AI Voice (Verified)", "ok");
    } else if (st.voice_pack_detected === "lite") {
      setVal("ov-voice", "Lite (Stock Voice)", "warn");
    } else if (st.voice_pack_detected === "stock") {
      setVal("ov-voice", "Unpatched Stock RPF!", "bad");
    } else {
      setVal("ov-voice", "—", "warn");
    }
    setVal("ov-latest", st.latest_release ? st.latest_release.tag : "Unknown", st.latest_release ? "ok" : "warn");

    // Settings tab
    $("mirror-path").textContent = st.mirror_game_dir || "Auto-placed beside stock game";
    const mState = $("mirror-state");
    if (!st.mirror_same_drive) {
      mState.textContent = "Different drive from stock game (hardlinks require same NTFS drive).";
      mState.className = "state bad";
    } else if (st.mirror_exists) {
      mState.textContent = "Mirror present on same drive (zero-space hardlinks supported).";
      mState.className = "state ok";
    } else {
      mState.textContent = "Will be created automatically on Install.";
      mState.className = "state";
    }
    $("sel-workers").value = String(st.pipeline_workers || 16);
    $("sel-inworld").value = String(st.in_world_workers || 8);
    $("chk-fullcopy").checked = !!st.allow_full_copy;
    $("btn-open-mirror").disabled = !st.mirror_exists;
    $("btn-open-logs").disabled = !st.launcher_dir;
    $("btn-uninstall-dll").disabled = st.busy || st.game_running || st.launcher_kind === "none";
    $("btn-uninstall-all").disabled = st.busy || st.game_running || (st.launcher_kind === "none" && !st.mirror_exists);

    // Play button + Helpbar
    const play = $("btn-play");
    play.disabled = st.busy || st.game_running || !st.ready_to_play;
    play.querySelector("span").textContent = st.game_running ? "Running" : "Play";

    if (st.game_running) {
      $("help").textContent = "Close the Xbox title / VODKA / LARP before installing, repairing, or uninstalling.";
    } else if (st.ready_to_play) {
      $("help").textContent = `All set! Click PLAY to launch ${st.launcher_kind.toUpperCase()} pointed at your isolated Mandy Overhaul mirror.`;
    } else if (!st.stock_valid) {
      $("help").textContent = "Step 1: Browse to your unmodified the Xbox title (1.0.2.1) folder containing game_scarlett_master.exe.";
    } else if (st.launcher_kind === "none") {
      $("help").textContent = "Step 2: Browse to a dedicated standalone VODKA (recommended) or LARP folder.";
    } else {
      $("help").textContent = "Step 3: Choose Full (+AI Voice Pack) or Lite, then click Install.";
    }
  }

  async function refresh() {
    try {
      const st = await invoke("get_status");
      render(st);
    } catch (e) {
      toast(String(e));
    }
  }

  // Progress listener
  listen("progress", (ev) => {
    const p = ev.payload;
    const box = $("progress");
    const bar = $("bar");
    box.hidden = false;
    bar.classList.toggle("indeterminate", !!p.indeterminate);
    bar.style.width = `${Math.max(0, Math.min(100, p.pct || 0))}%`;
    $("progress-text").textContent = `${p.stage}: ${p.detail}`;
    $("help").textContent = `${p.stage} — ${p.detail}`;
  });
  listen("status-refresh", () => refresh());

  // Window chrome & tabs
  $("win-min").onclick = () => appWindow.minimize();
  $("win-close").onclick = () => appWindow.close();
  document.querySelectorAll("#tabs button[data-tab]").forEach((b) => {
    b.onclick = () => setTab(b.dataset.tab);
  });
  window.addEventListener("keydown", (e) => {
    if (e.target.tagName === "INPUT" || e.target.tagName === "SELECT") return;
    if (e.key === "q" || e.key === "Q") {
      const i = (TABS.indexOf(currentTab) + TABS.length - 1) % TABS.length;
      setTab(TABS[i]);
    } else if (e.key === "e" || e.key === "E") {
      const i = (TABS.indexOf(currentTab) + 1) % TABS.length;
      setTab(TABS[i]);
    }
  });

  // Folder pickers & options
  $("btn-pick-stock").onclick = async () => {
    try { render(await invoke("pick_stock_dir")); } catch (e) { toast(String(e)); }
  };
  $("btn-pick-launcher").onclick = async () => {
    try { render(await invoke("pick_launcher_dir")); } catch (e) { toast(String(e)); }
  };
  $("btn-pick-mirror").onclick = async () => {
    try { render(await invoke("pick_mirror_dir")); } catch (e) { toast(String(e)); }
  };
  $("btn-change-mirror-1").onclick = async () => {
    try { render(await invoke("pick_mirror_dir")); } catch (e) { toast(String(e)); }
  };
  $("btn-open-mirror-1").onclick = () => invoke("open_folder", { path: currentStatus?.mirror_game_dir || "" }).catch((e) => toast(String(e)));
  $("btn-autodetect").onclick = async () => {
    try {
      const st = await invoke("auto_detect_now");
      render(st);
      toast("Auto-detect finished!", true);
    } catch (e) { toast(String(e)); }
  };
  $("chk-voice").onchange = async (e) => {
    try { render(await invoke("set_option", { key: "include_voice", value: e.target.checked })); } catch (err) { toast(String(err)); }
  };
  $("chk-fullcopy").onchange = async (e) => {
    try { render(await invoke("set_option", { key: "allow_full_copy", value: e.target.checked })); } catch (err) { toast(String(err)); }
  };
  $("sel-workers").onchange = async (e) => {
    try { render(await invoke("set_option", { key: "pipeline_workers", value: Number(e.target.value) })); } catch (err) { toast(String(err)); }
  };
  $("sel-inworld").onchange = async (e) => {
    try { render(await invoke("set_option", { key: "in_world_workers", value: Number(e.target.value) })); } catch (err) { toast(String(err)); }
  };

  // Install online
  $("btn-install").onclick = async () => {
    if (currentStatus && currentStatus.conflicting_dlls && currentStatus.conflicting_dlls.length > 0) {
      const proceed = await confirmModal(
        "Mod Compatibility Warning",
        `Other DLL mod(s) were detected in mods\\:\n${currentStatus.conflicting_dlls.join(", ")}\n\n` +
        "Mandy Overhaul is NOT compatible with BBC Mods or other gameplay/wardrobe DLLs and may crash or conflict.\n" +
        "We strongly recommend canceling and using a dedicated standalone VODKA copy.\n\nContinue anyway?"
      );
      if (!proceed) return;
    }
    $("progress").hidden = false;
    try {
      const st = await invoke("install_online");
      render(st);
      showBanner("Install Complete", "Mandy Total Conversion Overhaul is ready to play!");
      toast("Install complete! Click PLAY to launch.", true);
    } catch (e) {
      toast(String(e));
      showBanner("Install Failed", "Check the error message for details.", true);
      await refresh();
    }
  };

  // Install offline from local zips
  $("btn-offline").onclick = async () => {
    $("progress").hidden = false;
    try {
      const st = await invoke("install_offline");
      render(st);
      if (st.ready_to_play) {
        showBanner("Offline Install Complete", "Mandy Total Conversion Overhaul is ready!");
      }
    } catch (e) {
      toast(String(e));
      await refresh();
    }
  };

  // Verify
  async function runVerify() {
    $("progress").hidden = false;
    try {
      const rep = await invoke("verify_install");
      await confirmModal(
        rep.ok ? "Verification Passed" : "Verification Found Issues",
        rep.summary,
        rep.lines.join("\n"),
        false
      );
    } catch (e) {
      toast(String(e));
    } finally {
      $("progress").hidden = true;
      await refresh();
    }
  }
  $("btn-verify").onclick = runVerify;
  $("btn-verify-2").onclick = runVerify;

  // Check updates
  $("btn-check-upd").onclick = async () => {
    try {
      const st = await invoke("check_update");
      render(st);
      if (st.latest_release) {
        toast(`Latest release on GitHub: ${st.latest_release.tag}`, true);
      } else {
        toast("Could not reach GitHub Releases.");
      }
    } catch (e) {
      toast(String(e));
    }
  };

  // Uninstall
  $("btn-uninstall-dll").onclick = async () => {
    const ok = await confirmModal(
      "Remove Mod DLL",
      "Remove mandy_overhaul.dll from your VODKA/LARP mods folder and point VODKA back to stock game?\nYour patched mirror and saves will be kept."
    );
    if (!ok) return;
    try {
      render(await invoke("uninstall_mod", { deleteMirror: false }));
      toast("Removed mandy_overhaul.dll.", true);
    } catch (e) {
      toast(String(e));
    }
  };
  $("btn-uninstall-all").onclick = async () => {
    const ok = await confirmModal(
      "Remove Mod DLL + Isolated Mirror",
      "Remove mandy_overhaul.dll AND permanently delete the isolated game-mandy-overhaul mirror folder?\n\nYour stock game folder and saves will NOT be touched."
    );
    if (!ok) return;
    try {
      render(await invoke("uninstall_mod", { deleteMirror: true }));
      toast("Uninstalled Mandy Overhaul and removed isolated mirror.", true);
    } catch (e) {
      toast(String(e));
    }
  };

  // Launch & external links
  $("btn-play").onclick = async () => {
    try {
      render(await invoke("launch_game"));
      toast("Launching emulator...", true);
    } catch (e) {
      toast(String(e));
    }
  };
  $("btn-open-mirror").onclick = () => invoke("open_folder", { path: currentStatus?.mirror_game_dir || "" }).catch((e) => toast(String(e)));
  $("btn-open-logs").onclick = () => invoke("open_folder", { path: (currentStatus?.launcher_dir || "") + "\\logs" }).catch((e) => toast(String(e)));
  $("btn-get-vodka").onclick = () => invoke("open_url", { which: "vodka" }).catch((e) => toast(String(e)));
  $("btn-open-repo").onclick = () => invoke("open_url", { which: "repo" }).catch((e) => toast(String(e)));
  $("btn-open-releases").onclick = () => invoke("open_url", { which: "releases" }).catch((e) => toast(String(e)));

  // Initial load + periodic process check
  refresh();
  setInterval(() => {
    if (!currentStatus || !currentStatus.busy) refresh();
  }, 4000);
})();
