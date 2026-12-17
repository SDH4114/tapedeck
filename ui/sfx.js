// Button sounds, synthesized with Web Audio like the ambient mix: no files.
// A tape deck has heavy piano keys, a motor and small switches, so each kind
// of control gets its own click. sfx.play(name) is safe to call anywhere.

const sfx = (() => {
  let ctx = null;
  let master = null;
  let noise = null;
  let enabled = true;
  let volume = 0.5;

  function audio() {
    if (!ctx) {
      ctx = new AudioContext();
      master = ctx.createGain();
      master.connect(ctx.destination);
      // One second of white noise, reused by every click.
      noise = ctx.createBuffer(1, ctx.sampleRate, ctx.sampleRate);
      const data = noise.getChannelData(0);
      for (let i = 0; i < data.length; i++) data[i] = Math.random() * 2 - 1;
    }
    if (ctx.state === "suspended") ctx.resume();
    master.gain.value = volume * 0.9;
    return ctx;
  }

  // A filtered noise burst: the contact of plastic and metal.
  function click(at, freq, q, length, gain) {
    const src = ctx.createBufferSource();
    src.buffer = noise;
    const bp = ctx.createBiquadFilter();
    bp.type = "bandpass";
    bp.frequency.value = freq;
    bp.Q.value = q;
    const env = ctx.createGain();
    env.gain.setValueAtTime(0, at);
    env.gain.linearRampToValueAtTime(gain, at + 0.001);
    env.gain.exponentialRampToValueAtTime(0.0001, at + length);
    src.connect(bp).connect(env).connect(master);
    src.start(at, Math.random() * 0.5);
    src.stop(at + length + 0.02);
  }

  // A short falling sine: the body of a key hitting its stop.
  function thump(at, from, to, length, gain) {
    const osc = ctx.createOscillator();
    osc.frequency.setValueAtTime(from, at);
    osc.frequency.exponentialRampToValueAtTime(to, at + length);
    const env = ctx.createGain();
    env.gain.setValueAtTime(0, at);
    env.gain.linearRampToValueAtTime(gain, at + 0.003);
    env.gain.exponentialRampToValueAtTime(0.0001, at + length);
    osc.connect(env).connect(master);
    osc.start(at);
    osc.stop(at + length + 0.02);
  }

  // Tape motor spinning up or down: a low buzz through a soft filter.
  function motor(at, from, to, length, gain) {
    const osc = ctx.createOscillator();
    osc.type = "sawtooth";
    osc.frequency.setValueAtTime(from, at);
    osc.frequency.linearRampToValueAtTime(to, at + length);
    const lp = ctx.createBiquadFilter();
    lp.type = "lowpass";
    lp.frequency.value = 260;
    const env = ctx.createGain();
    env.gain.setValueAtTime(0, at);
    env.gain.linearRampToValueAtTime(gain, at + length * 0.3);
    env.gain.exponentialRampToValueAtTime(0.0001, at + length);
    osc.connect(lp).connect(env).connect(master);
    osc.start(at);
    osc.stop(at + length + 0.02);
  }

  function bell(at, freq, length, gain) {
    for (const [mult, g] of [[1, 1], [2.76, 0.4], [5.4, 0.15]]) {
      const osc = ctx.createOscillator();
      osc.frequency.value = freq * mult;
      const env = ctx.createGain();
      env.gain.setValueAtTime(0, at);
      env.gain.linearRampToValueAtTime(gain * g, at + 0.004);
      env.gain.exponentialRampToValueAtTime(0.0001, at + length / mult ** 0.5);
      osc.connect(env).connect(master);
      osc.start(at);
      osc.stop(at + length + 0.02);
    }
  }

  const SOUNDS = {
    // Transport key: the press, then the latch catching.
    key(t) {
      click(t, 2400, 1.4, 0.014, 0.55);
      thump(t, 150, 60, 0.07, 0.35);
      click(t + 0.028, 1700, 2, 0.012, 0.28);
    },
    play(t) {
      SOUNDS.key(t);
      motor(t + 0.04, 30, 62, 0.45, 0.05);
    },
    stop(t) {
      click(t, 1500, 1.2, 0.02, 0.6);
      thump(t, 120, 45, 0.1, 0.45);
      motor(t, 62, 25, 0.35, 0.04);
    },
    // Tab: a chunky selector switch.
    tab(t) {
      click(t, 3000, 2.5, 0.01, 0.4);
      thump(t, 240, 120, 0.035, 0.14);
    },
    chip(t) {
      click(t, 3800, 3, 0.008, 0.32);
    },
    button(t) {
      click(t, 2700, 2, 0.012, 0.4);
      thump(t, 190, 90, 0.04, 0.18);
    },
    // Slide switch: two small clicks as it snaps over.
    toggle(t) {
      click(t, 3200, 3, 0.007, 0.32);
      click(t + 0.03, 2300, 3, 0.009, 0.3);
    },
    tick(t) {
      click(t, 5200, 6, 0.005, 0.16);
    },
    select(t) {
      click(t, 3400, 3, 0.008, 0.26);
      thump(t + 0.005, 900, 700, 0.05, 0.05);
    },
    ding(t) {
      bell(t, 1318, 0.9, 0.08);
    },
    // Eject / open a lid: a click and a little spring.
    open(t) {
      click(t, 2000, 1.5, 0.012, 0.45);
      thump(t + 0.012, 420, 160, 0.09, 0.12);
    },
    error(t) {
      thump(t, 140, 130, 0.12, 0.2);
      thump(t + 0.15, 110, 100, 0.16, 0.2);
    },
  };

  let lastTick = 0;

  return {
    configure(on, vol) {
      enabled = on;
      volume = Math.max(0, Math.min(1, vol));
    },
    play(name) {
      if (!enabled || volume <= 0 || !SOUNDS[name]) return;
      // Slider detents and repeated ticks: at most ~25 per second.
      const now = performance.now();
      if (name === "tick") {
        if (now - lastTick < 40) return;
        lastTick = now;
      }
      try {
        const c = audio();
        SOUNDS[name](c.currentTime + 0.002);
      } catch (e) {
        console.warn("sfx", e);
      }
    },
  };
})();
