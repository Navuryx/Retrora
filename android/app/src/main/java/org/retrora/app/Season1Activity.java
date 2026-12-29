package org.retrora.app;

import android.app.Activity;
import android.content.pm.ActivityInfo;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.os.Bundle;
import android.view.Choreographer;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.SeekBar;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Season 1 (1.8.1) play screen: downloads the paks if needed, then runs the native engine into a {@link SurfaceView}
 * with the browser / iOS touch layout (move stick left, look drag right, FIRE / JUMP / ...).
 */
public final class Season1Activity extends Activity implements SurfaceHolder.Callback, Choreographer.FrameCallback {
    private Season1Downloader downloader;
    private FrameLayout root;
    private SurfaceView surfaceView;
    private TextView status;
    private ProgressBar progress;
    private LinearLayout lobby;
    private TextView notice;
    private LinearLayout loadingOverlay;
    private TextView loadingText;
    private FrameLayout hudOverlay;
    private TextView hudStats;
    private TextView hudPrompt;
    private TextView hudWeapon;
    private ProgressBar hudShield;
    private ProgressBar hudHealth;
    private LinearLayout endOverlay;
    private TextView endTitle;
    private TextView endDetail;
    private TouchOverlay touch;
    private Season1Audio audio;
    private boolean started;
    private boolean running;
    private boolean inMatch;
    private boolean joiningOnline;
    private int botCount = 49;
    private float hudClock;
    private final float[] padAxes = new float[4];
    private final float[] padButtons = new float[17];
    private long lastFrameNanos;
    private String playerName = "Player";
    private String token = "";

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        hideSystemBars();
        if (getIntent() != null) {
            String n = getIntent().getStringExtra("name");
            if (n != null && !n.isEmpty()) playerName = n;
            String t = getIntent().getStringExtra("token");
            if (t != null) token = t;
        }

        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        setContentView(root);

        status = new TextView(this);
        status.setTextColor(Color.WHITE);
        status.setTextSize(16);
        status.setGravity(Gravity.CENTER);
        progress = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        progress.setMax(1000);
        LinearLayout boot = new LinearLayout(this);
        boot.setOrientation(LinearLayout.VERTICAL);
        boot.setGravity(Gravity.CENTER);
        boot.setPadding(dp(24), dp(24), dp(24), dp(24));
        boot.addView(status, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        boot.addView(progress, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        Button back = new Button(this);
        back.setText("Back");
        back.setOnClickListener(v -> finish());
        boot.addView(back, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        root.addView(boot, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        if (!Season1Engine.linked()) {
            status.setText("This Retrora build does not include Season 1. Update Retrora.");
            progress.setVisibility(View.GONE);
            return;
        }

        downloader = new Season1Downloader(this);
        if (downloader.installed()) {
            beginGame(boot);
        } else {
            status.setText("Getting ready");
            downloader.start(new Season1Downloader.Listener() {
                @Override
                public void onProgress(String s, double fraction) {
                    status.setText(s);
                    progress.setProgress((int) Math.round(fraction * 1000));
                }

                @Override
                public void onDone() {
                    beginGame(boot);
                }

                @Override
                public void onFailed(String why) {
                    status.setText(why);
                    progress.setVisibility(View.GONE);
                }
            });
        }
    }

    private void beginGame(View boot) {
        root.removeView(boot);
        surfaceView = new SurfaceView(this);
        surfaceView.getHolder().addCallback(this);
        root.addView(surfaceView, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        lobby = new LinearLayout(this);
        lobby.setOrientation(LinearLayout.VERTICAL);
        lobby.setPadding(dp(28), dp(28), dp(28), dp(28));
        lobby.setBackgroundColor(Color.argb(140, 0, 0, 0));
        TextView title = new TextView(this);
        title.setText("SEASON 1");
        title.setTextColor(Color.WHITE);
        title.setTextSize(28);
        title.setTypeface(title.getTypeface(), android.graphics.Typeface.BOLD);
        lobby.addView(title);
        TextView sub = new TextView(this);
        sub.setText("1.8.1 · the original island");
        sub.setTextColor(Color.argb(200, 255, 255, 255));
        lobby.addView(sub);
        Button solo = new Button(this);
        solo.setText("Play Solo with " + botCount + " bots");
        solo.setOnClickListener(v -> {
            joiningOnline = false;
            String err = Season1Engine.nativeCommand("{\"cmd\":\"solo\",\"bots\":" + botCount + ",\"seed\":" + (1 + (int) (Math.random() * 999_999)) + "}");
            if (err != null) notice.setText(err);
        });
        lobby.addView(solo);
        SeekBar botsSlider = new SeekBar(this);
        botsSlider.setMax(98);
        botsSlider.setProgress(botCount - 1);
        botsSlider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar bar, int p, boolean fromUser) {
                botCount = p + 1;
                solo.setText("Play Solo with " + botCount + " bots");
            }
            @Override public void onStartTrackingTouch(SeekBar bar) {}
            @Override public void onStopTrackingTouch(SeekBar bar) {}
        });
        lobby.addView(botsSlider);
        Button online = new Button(this);
        online.setText("Play Online");
        online.setOnClickListener(v -> {
            if (token == null || token.isEmpty()) {
                notice.setText("Sign in on the Account page to play online.");
                return;
            }
            String err = Season1Engine.nativeCommand("{\"cmd\":\"online\",\"token\":" + jsonString(token) + ",\"mode\":\"solo\",\"fill\":true}");
            if (err != null) {
                joiningOnline = false;
                notice.setText(err);
            } else {
                joiningOnline = true;
                notice.setText("Joining the match");
            }
        });
        lobby.addView(online);
        Button leave = new Button(this);
        leave.setText("Back to Retrora");
        leave.setOnClickListener(v -> finish());
        lobby.addView(leave);
        notice = new TextView(this);
        notice.setTextColor(Color.YELLOW);
        lobby.addView(notice);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(dp(280), FrameLayout.LayoutParams.WRAP_CONTENT);
        lp.gravity = Gravity.START | Gravity.CENTER_VERTICAL;
        lp.leftMargin = dp(20);
        root.addView(lobby, lp);

        touch = new TouchOverlay(this);
        touch.setVisibility(View.GONE);
        root.addView(touch, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        buildMatchOverlays();
    }

    private void buildMatchOverlays() {
        loadingOverlay = new LinearLayout(this);
        loadingOverlay.setOrientation(LinearLayout.VERTICAL);
        loadingOverlay.setGravity(Gravity.CENTER);
        loadingOverlay.setVisibility(View.GONE);
        loadingOverlay.addView(new ProgressBar(this));
        loadingText = new TextView(this);
        loadingText.setTextColor(Color.WHITE);
        loadingText.setTextSize(15);
        loadingText.setPadding(0, dp(10), 0, 0);
        loadingOverlay.addView(loadingText);
        root.addView(loadingOverlay, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        hudOverlay = new FrameLayout(this);
        hudOverlay.setVisibility(View.GONE);
        Button leaveMatch = new Button(this);
        leaveMatch.setText("LEAVE");
        leaveMatch.setOnClickListener(v -> Season1Engine.nativeCommand("{\"cmd\":\"leave\"}"));
        FrameLayout.LayoutParams leaveLp = new FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP | Gravity.START);
        leaveLp.leftMargin = dp(16);
        leaveLp.topMargin = dp(12);
        hudOverlay.addView(leaveMatch, leaveLp);

        LinearLayout topRight = new LinearLayout(this);
        topRight.setOrientation(LinearLayout.VERTICAL);
        topRight.setGravity(Gravity.END);
        hudStats = new TextView(this);
        hudStats.setTextColor(Color.WHITE);
        hudStats.setTextSize(15);
        hudStats.setShadowLayer(4f, 0f, 1f, Color.BLACK);
        topRight.addView(hudStats);
        hudPrompt = new TextView(this);
        hudPrompt.setTextColor(Color.rgb(255, 224, 102));
        hudPrompt.setTextSize(13);
        hudPrompt.setShadowLayer(4f, 0f, 1f, Color.BLACK);
        topRight.addView(hudPrompt);
        FrameLayout.LayoutParams trLp = new FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP | Gravity.END);
        trLp.rightMargin = dp(18);
        trLp.topMargin = dp(14);
        hudOverlay.addView(topRight, trLp);

        LinearLayout bars = new LinearLayout(this);
        bars.setOrientation(LinearLayout.VERTICAL);
        hudShield = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        hudShield.setMax(100);
        hudShield.setProgressTintList(android.content.res.ColorStateList.valueOf(Color.rgb(56, 189, 248)));
        hudHealth = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        hudHealth.setMax(100);
        hudHealth.setProgressTintList(android.content.res.ColorStateList.valueOf(Color.rgb(74, 222, 128)));
        bars.addView(hudShield, new LinearLayout.LayoutParams(dp(180), dp(12)));
        LinearLayout.LayoutParams hpLp = new LinearLayout.LayoutParams(dp(180), dp(14));
        hpLp.topMargin = dp(4);
        bars.addView(hudHealth, hpLp);
        FrameLayout.LayoutParams barsLp = new FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM | Gravity.START);
        barsLp.leftMargin = dp(18);
        barsLp.bottomMargin = dp(18);
        hudOverlay.addView(bars, barsLp);

        hudWeapon = new TextView(this);
        hudWeapon.setTextColor(Color.WHITE);
        hudWeapon.setTextSize(14);
        hudWeapon.setShadowLayer(4f, 0f, 1f, Color.BLACK);
        FrameLayout.LayoutParams wLp = new FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM | Gravity.END);
        wLp.rightMargin = dp(18);
        wLp.bottomMargin = dp(18);
        hudOverlay.addView(hudWeapon, wLp);

        endOverlay = new LinearLayout(this);
        endOverlay.setOrientation(LinearLayout.VERTICAL);
        endOverlay.setGravity(Gravity.CENTER);
        endOverlay.setBackgroundColor(Color.argb(190, 8, 12, 24));
        endOverlay.setVisibility(View.GONE);
        endTitle = new TextView(this);
        endTitle.setTextColor(Color.WHITE);
        endTitle.setTextSize(28);
        endTitle.setGravity(Gravity.CENTER);
        endOverlay.addView(endTitle);
        endDetail = new TextView(this);
        endDetail.setTextColor(Color.rgb(210, 220, 240));
        endDetail.setTextSize(16);
        endDetail.setGravity(Gravity.CENTER);
        endDetail.setPadding(0, dp(8), 0, dp(16));
        endOverlay.addView(endDetail);
        Button backLobby = new Button(this);
        backLobby.setText("Back to the lobby");
        backLobby.setOnClickListener(v -> Season1Engine.nativeCommand("{\"cmd\":\"leave\"}"));
        endOverlay.addView(backLobby);
        root.addView(hudOverlay, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        root.addView(endOverlay, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
    }

    private void hideSystemBars() {
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController c = getWindow().getInsetsController();
            if (c != null) {
                c.hide(WindowInsets.Type.systemBars());
                c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            //noinspection deprecation
            getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) hideSystemBars();
    }

    private void clearGamepad() {
        java.util.Arrays.fill(padAxes, 0f);
        java.util.Arrays.fill(padButtons, 0f);
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent e) {
        if ((e.getSource() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK && e.getAction() == MotionEvent.ACTION_MOVE) {
            padAxes[0] = e.getAxisValue(MotionEvent.AXIS_X);
            padAxes[1] = e.getAxisValue(MotionEvent.AXIS_Y);
            float rx = e.getAxisValue(MotionEvent.AXIS_Z);
            if (rx == 0f) rx = e.getAxisValue(MotionEvent.AXIS_RX);
            float ry = e.getAxisValue(MotionEvent.AXIS_RZ);
            if (ry == 0f) ry = e.getAxisValue(MotionEvent.AXIS_RY);
            padAxes[2] = rx;
            padAxes[3] = ry;
            padButtons[6] = Math.max(e.getAxisValue(MotionEvent.AXIS_LTRIGGER), e.getAxisValue(MotionEvent.AXIS_BRAKE));
            padButtons[7] = Math.max(e.getAxisValue(MotionEvent.AXIS_RTRIGGER), e.getAxisValue(MotionEvent.AXIS_GAS));
            float hx = e.getAxisValue(MotionEvent.AXIS_HAT_X), hy = e.getAxisValue(MotionEvent.AXIS_HAT_Y);
            padButtons[12] = hy < -0.5f ? 1f : 0f;
            padButtons[13] = hy > 0.5f ? 1f : 0f;
            padButtons[14] = hx < -0.5f ? 1f : 0f;
            padButtons[15] = hx > 0.5f ? 1f : 0f;
            if (inMatch) return true;
        }
        return super.onGenericMotionEvent(e);
    }

    private static int padButtonIndex(int keyCode) {
        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_A: return 0;
            case KeyEvent.KEYCODE_BUTTON_B: return 1;
            case KeyEvent.KEYCODE_BUTTON_X: return 2;
            case KeyEvent.KEYCODE_BUTTON_Y: return 3;
            case KeyEvent.KEYCODE_BUTTON_L1: return 4;
            case KeyEvent.KEYCODE_BUTTON_R1: return 5;
            case KeyEvent.KEYCODE_BUTTON_L2: return 6;
            case KeyEvent.KEYCODE_BUTTON_R2: return 7;
            case KeyEvent.KEYCODE_BUTTON_SELECT: return 8;
            case KeyEvent.KEYCODE_BUTTON_START: return 9;
            case KeyEvent.KEYCODE_BUTTON_THUMBL: return 10;
            case KeyEvent.KEYCODE_BUTTON_THUMBR: return 11;
            case KeyEvent.KEYCODE_DPAD_UP: return 12;
            case KeyEvent.KEYCODE_DPAD_DOWN: return 13;
            case KeyEvent.KEYCODE_DPAD_LEFT: return 14;
            case KeyEvent.KEYCODE_DPAD_RIGHT: return 15;
            case KeyEvent.KEYCODE_BUTTON_MODE: return 16;
            default: return -1;
        }
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent e) {
        if ((e.getSource() & (InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_DPAD | InputDevice.SOURCE_JOYSTICK)) != 0) {
            int idx = padButtonIndex(keyCode);
            if (idx >= 0) {
                padButtons[idx] = 1f;
                if (inMatch) return true;
            }
        }
        return super.onKeyDown(keyCode, e);
    }

    @Override
    public boolean onKeyUp(int keyCode, KeyEvent e) {
        if ((e.getSource() & (InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_DPAD | InputDevice.SOURCE_JOYSTICK)) != 0) {
            int idx = padButtonIndex(keyCode);
            if (idx >= 0) {
                padButtons[idx] = 0f;
                if (inMatch) return true;
            }
        }
        return super.onKeyUp(keyCode, e);
    }

    private void updateHud() {
        try {
            String raw = Season1Engine.nativeQuery("hud");
            if (raw == null || raw.isEmpty()) return;
            JSONObject hud = new JSONObject(raw);
            touch.setHud(hud);
            hudStats.setText(hud.optInt("players_left", 0) + " LEFT   " + hud.optInt("kills", 0) + " KILLS");
            hudPrompt.setText(hud.optString("prompt", ""));
            hudShield.setMax(Math.max(1, hud.optInt("max_shield", 100)));
            hudShield.setProgress(Math.max(0, hud.optInt("shield", 0)));
            hudHealth.setMax(Math.max(1, hud.optInt("max_health", 100)));
            hudHealth.setProgress(Math.max(0, hud.optInt("health", 100)));
            String weapon = hud.optString("weapon", "");
            if (weapon.isEmpty()) {
                hudWeapon.setText("");
            } else {
                hudWeapon.setText(weapon + "  " + hud.optInt("loaded", 0) + " / " + hud.optInt("reserve", 0));
            }
            JSONObject ended = hud.optJSONObject("ended");
            if (ended != null) {
                boolean won = ended.optBoolean("won", false);
                endTitle.setText(won ? "#1 VICTORY ROYALE" : "ELIMINATED");
                endDetail.setText("Place " + ended.optInt("place", 0) + " · " + ended.optInt("kills", 0) + " kills");
                endOverlay.setVisibility(View.VISIBLE);
            } else {
                endOverlay.setVisibility(View.GONE);
            }
        } catch (Exception ignored) {}
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {}

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (width <= 0 || height <= 0) return;
        if (!started) {
            String settings = "{\"name\":" + jsonString(playerName) + ",\"content_build\":\"1.8.1\",\"sensitivity\":1.0,\"view_distance\":50000}";
            String err = Season1Engine.nativeStart(holder.getSurface(), width, height, downloader.paksDirectory().getAbsolutePath(), settings);
            if (err != null) {
                status = new TextView(this);
                status.setTextColor(Color.WHITE);
                status.setText(err);
                status.setGravity(Gravity.CENTER);
                root.addView(status, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
                return;
            }
            started = true;
            running = true;
            if (audio == null) audio = new Season1Audio(this);
            lastFrameNanos = 0;
            Choreographer.getInstance().postFrameCallback(this);
        } else {
            Season1Engine.nativeResize(width, height);
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        if (audio != null) audio.setPaused(true);
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (audio != null) audio.setPaused(false);
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        running = false;
        Choreographer.getInstance().removeFrameCallback(this);
        if (audio != null) {
            audio.release();
            audio = null;
        }
        if (started) {
            Season1Engine.nativeStop();
            started = false;
        }
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        if (!running) return;
        float dt = lastFrameNanos == 0 ? 1f / 60f : Math.min(0.25f, (frameTimeNanos - lastFrameNanos) / 1_000_000_000f);
        lastFrameNanos = frameTimeNanos;
        int state = Season1Engine.nativeFrame(dt, padAxes, padButtons);
        inMatch = state == 2;
        if (state >= 1 && audio != null) {
            audio.drain(Season1Engine.nativeQuery("audio"));
        }
        if (state == 1) {
            joiningOnline = false;
            clearGamepad();
            loadingOverlay.setVisibility(View.GONE);
            lobby.setVisibility(View.VISIBLE);
            touch.setVisibility(View.GONE);
            hudOverlay.setVisibility(View.GONE);
            endOverlay.setVisibility(View.GONE);
        } else if (state == 2) {
            loadingOverlay.setVisibility(View.GONE);
            lobby.setVisibility(View.GONE);
            touch.setVisibility(View.VISIBLE);
            hudOverlay.setVisibility(View.VISIBLE);
            hudClock += dt;
            if (hudClock >= 0.1f) {
                hudClock = 0f;
                updateHud();
                if (joiningOnline) {
                    try {
                        String rawOnline = Season1Engine.nativeQuery("online");
                        if (rawOnline != null && !rawOnline.isEmpty()) {
                            JSONObject o = new JSONObject(rawOnline);
                            if (o.optBoolean("welcomed", false)) {
                                joiningOnline = false;
                                Season1Engine.nativeCommand("{\"cmd\":\"lobby\",\"on\":false}");
                            } else if ("closed".equals(o.optString("state"))) {
                                joiningOnline = false;
                                notice.setText(o.optString("error", "Disconnected from match server."));
                                Season1Engine.nativeCommand("{\"cmd\":\"leave\"}");
                            }
                        }
                    } catch (Exception ignored) {}
                }
            }
        } else if (state < 0) {
            running = false;
            clearGamepad();
            loadingOverlay.setVisibility(View.GONE);
            hudOverlay.setVisibility(View.GONE);
            endOverlay.setVisibility(View.GONE);
            String why = Season1Engine.nativeQuery("error");
            notice.setText(why.isEmpty() ? "The game stopped." : why);
            lobby.setVisibility(View.VISIBLE);
            touch.setVisibility(View.GONE);
            return;
        } else {
            clearGamepad();
            lobby.setVisibility(View.GONE);
            touch.setVisibility(View.GONE);
            hudOverlay.setVisibility(View.GONE);
            endOverlay.setVisibility(View.GONE);
            loadingOverlay.setVisibility(View.VISIBLE);
            String loading = Season1Engine.nativeQuery("loading");
            loadingText.setText(loading == null || loading.isEmpty() ? "Loading Season 1..." : loading);
        }
        Choreographer.getInstance().postFrameCallback(this);
    }

    @Override
    protected void onDestroy() {
        running = false;
        Choreographer.getInstance().removeFrameCallback(this);
        if (audio != null) {
            audio.release();
            audio = null;
        }
        if (downloader != null) downloader.cancel();
        if (started) {
            Season1Engine.nativeStop();
            started = false;
        }
        super.onDestroy();
    }

    private static String jsonString(String s) {
        return JSONObject.quote(s == null ? "" : s);
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    /** SoundPool for short SFX (<=780 KB PCM) and MediaPlayer for longer loops/cues (>1 MB PCM). */
    private static final class Season1Audio {
        private static final String[] SHORT_SFX = {
            "rifle", "pump_shotgun", "tactical_shotgun", "pistol", "submachine_gun", "revolver",
            "pickaxe", "pickaxe_swing_01", "pickaxe_swing_02", "pickaxe_swing_03", "pickaxe_swing_04",
            "jump", "land", "footstep", "glider", "glider_close", "build", "llama_break", "hurt", "ui"
        };
        private final android.content.res.AssetManager assets;
        private final android.media.SoundPool pool;
        private final java.util.HashMap<String, Integer> ids = new java.util.HashMap<>();
        private android.media.MediaPlayer loopPlayer;

        Season1Audio(Activity host) {
            this.assets = host.getAssets();
            android.media.AudioAttributes attrs = new android.media.AudioAttributes.Builder()
                .setUsage(android.media.AudioAttributes.USAGE_GAME)
                .setContentType(android.media.AudioAttributes.CONTENT_TYPE_SONIFICATION)
                .build();
            this.pool = new android.media.SoundPool.Builder().setMaxStreams(12).setAudioAttributes(attrs).build();
            for (String name : SHORT_SFX) {
                try (android.content.res.AssetFileDescriptor afd = assets.openFd("audio/" + name + ".m4a")) {
                    ids.put(name, pool.load(afd, 1));
                } catch (Exception ignored) {}
            }
        }

        void drain(String json) {
            if (json == null || json.length() <= 2) return;
            try {
                JSONArray cues = new JSONArray(json);
                for (int i = 0; i < cues.length(); i++) {
                    String cue = cues.optString(i, "");
                    if ("loop:stop".equals(cue)) {
                        stopLoop();
                    } else if (cue.startsWith("loop:")) {
                        String name = cue.substring(5);
                        startLoop(name, "lobby".equals(name) ? 0.28f : 0.35f);
                    } else {
                        Integer id = ids.get(cue);
                        float vol = ("footstep".equals(cue) || "storm".equals(cue)) ? 0.22f : 0.45f;
                        if (id != null) {
                            pool.play(id, vol, vol, 1, 0, 1f);
                        } else {
                            playLongOneShot(cue, vol);
                        }
                    }
                }
            } catch (Exception ignored) {}
        }

        private void startLoop(String name, float vol) {
            stopLoop();
            try (android.content.res.AssetFileDescriptor afd = assets.openFd("audio/" + name + ".m4a")) {
                android.media.MediaPlayer mp = new android.media.MediaPlayer();
                mp.setDataSource(afd.getFileDescriptor(), afd.getStartOffset(), afd.getLength());
                mp.setLooping(true);
                mp.setVolume(vol, vol);
                mp.prepare();
                mp.start();
                loopPlayer = mp;
            } catch (Exception ignored) {}
        }

        private void playLongOneShot(String name, float vol) {
            try (android.content.res.AssetFileDescriptor afd = assets.openFd("audio/" + name + ".m4a")) {
                android.media.MediaPlayer mp = new android.media.MediaPlayer();
                mp.setDataSource(afd.getFileDescriptor(), afd.getStartOffset(), afd.getLength());
                mp.setVolume(vol, vol);
                mp.setOnCompletionListener(android.media.MediaPlayer::release);
                mp.prepare();
                mp.start();
            } catch (Exception ignored) {}
        }

        private void stopLoop() {
            if (loopPlayer != null) {
                try { loopPlayer.stop(); } catch (Exception ignored) {}
                try { loopPlayer.release(); } catch (Exception ignored) {}
                loopPlayer = null;
            }
        }

        void setPaused(boolean paused) {
            if (loopPlayer == null) return;
            try { if (paused) loopPlayer.pause(); else loopPlayer.start(); } catch (Exception ignored) {}
        }

        void release() {
            stopLoop();
            pool.release();
        }
    }

    /** Full native touch layout: stick, look, action buttons, quickbar, build/edit bar, and skydiving lift. */
    private static final class TouchOverlay extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF stickBase = new RectF();
        private float stickX, stickY, stickKnobX, stickKnobY;
        private boolean stickActive;
        private boolean crouching;
        private boolean sprinting;
        private boolean building;
        private boolean editing;
        private boolean airborne;
        private int activeSlot;
        private final String[] slotLabels = {"AXE", "", "", "", "", ""};
        private float lookLastX = Float.NaN, lookLastY = Float.NaN;
        private final float range;
        private int stickPointer = -1, lookPointer = -1, firePointer = -1;
        private int jumpPointer = -1, aimPointer = -1, usePointer = -1, reloadPointer = -1;
        private int liftUpPointer = -1, liftDownPointer = -1;
        private final RectF fire = new RectF(), jump = new RectF(), aim = new RectF(), use = new RectF(), reload = new RectF();
        private final RectF crouch = new RectF(), sprint = new RectF(), build = new RectF(), edit = new RectF();
        private final RectF liftUp = new RectF(), liftDown = new RectF();
        private final RectF[] pieceRects = {new RectF(), new RectF(), new RectF(), new RectF(), new RectF()};
        private final String[] pieceLabels = {"WALL", "FLOOR", "STAIR", "ROOF", "MAT"};
        private final String[] pieceKeys = {"F1", "F2", "F3", "F4", "CycleMaterial"};
        private final RectF[] slotRects = {new RectF(), new RectF(), new RectF(), new RectF(), new RectF(), new RectF()};

        TouchOverlay(Season1Activity host) {
            super(host);
            range = host.dp(60);
            setWillNotDraw(false);
        }

        void setHud(JSONObject hud) {
            building = hud.optJSONObject("building") != null;
            editing = hud.optBoolean("editing", false);
            String phase = hud.optString("phase", "ground");
            airborne = !"ground".equals(phase);
            activeSlot = hud.optInt("slot", 0);
            JSONArray slots = hud.optJSONArray("slots");
            for (int i = 0; i < 6; i++) {
                String label = i == 0 ? "AXE" : "";
                if (slots != null && i < slots.length() && !slots.isNull(i)) {
                    String s = slots.optString(i, "");
                    if (!s.isEmpty()) label = s.length() > 5 ? s.substring(0, 5) : s;
                }
                slotLabels[i] = label;
            }
            invalidate();
        }

        @Override
        protected void onSizeChanged(int w, int h, int oldw, int oldh) {
            float u = h / 100f;
            fire.set(w - 32 * u, h - 62 * u, w - 12 * u, h - 42 * u);
            jump.set(w - 20 * u, h - 40 * u, w - 4 * u, h - 24 * u);
            aim.set(w - 48 * u, h - 74 * u, w - 32 * u, h - 58 * u);
            use.set(w - 48 * u, h - 52 * u, w - 32 * u, h - 40 * u);
            reload.set(w - 64 * u, h - 64 * u, w - 48 * u, h - 52 * u);
            crouch.set(w - 38 * u, h - 38 * u, w - 23 * u, h - 24 * u);
            sprint.set(5 * u, h - 50 * u, 20 * u, h - 36 * u);
            build.set(w - 19 * u, h - 80 * u, w - 4 * u, h - 66 * u);
            edit.set(w - 19 * u, h - 96 * u, w - 4 * u, h - 82 * u);
            liftUp.set(5 * u, h * 0.34f, 18 * u, h * 0.34f + 12 * u);
            liftDown.set(5 * u, h * 0.34f + 14 * u, 18 * u, h * 0.34f + 26 * u);
            float pw = 12 * u, pg = 1.5f * u;
            float pStart = (w - (5 * pw + 4 * pg)) * 0.5f;
            for (int i = 0; i < 5; i++) {
                float px = pStart + i * (pw + pg);
                pieceRects[i].set(px, 3 * u, px + pw, 13 * u);
            }
            float sw = 10 * u, sg = 1 * u;
            float sStart = w - 6 * sw - 5 * sg - 4 * u;
            for (int i = 0; i < 6; i++) {
                float sx = sStart + i * (sw + sg);
                slotRects[i].set(sx, h - 18 * u, sx + sw, h - 7 * u);
            }
        }

        private void tapKey(String code) {
            Season1Engine.nativeKey(code, true);
            Season1Engine.nativeKey(code, false);
        }

        @Override
        public boolean onTouchEvent(MotionEvent e) {
            int action = e.getActionMasked();
            int index = e.getActionIndex();
            int id = e.getPointerId(index);
            float x = e.getX(index), y = e.getY(index);
            switch (action) {
                case MotionEvent.ACTION_DOWN:
                case MotionEvent.ACTION_POINTER_DOWN:
                    if (fire.contains(x, y) && firePointer < 0) {
                        firePointer = id;
                        Season1Engine.nativeFire(1);
                    } else if (jump.contains(x, y) && jumpPointer < 0) {
                        jumpPointer = id;
                        if (crouching) {
                            crouching = false;
                            Season1Engine.nativeKey("ControlLeft", false);
                        }
                        Season1Engine.nativeKey("Space", true);
                    } else if (aim.contains(x, y) && aimPointer < 0) {
                        aimPointer = id;
                        Season1Engine.nativeAim(true);
                    } else if (use.contains(x, y) && usePointer < 0) {
                        usePointer = id;
                        Season1Engine.nativeKey("KeyE", true);
                    } else if (reload.contains(x, y) && reloadPointer < 0) {
                        reloadPointer = id;
                        Season1Engine.nativeKey("KeyR", true);
                    } else if (crouch.contains(x, y)) {
                        crouching = !crouching;
                        if (crouching && sprinting) {
                            sprinting = false;
                            Season1Engine.nativeKey("ShiftLeft", false);
                        }
                        Season1Engine.nativeKey("ControlLeft", crouching);
                    } else if (sprint.contains(x, y)) {
                        sprinting = !sprinting;
                        if (sprinting && crouching) {
                            crouching = false;
                            Season1Engine.nativeKey("ControlLeft", false);
                        }
                        Season1Engine.nativeKey("ShiftLeft", sprinting);
                    } else if (build.contains(x, y)) {
                        tapKey(editing ? "Backspace" : "KeyQ");
                    } else if (edit.contains(x, y)) {
                        tapKey("KeyG");
                    } else if (airborne && liftUp.contains(x, y) && liftUpPointer < 0) {
                        liftUpPointer = id;
                        Season1Engine.nativeLift(1f);
                    } else if (airborne && liftDown.contains(x, y) && liftDownPointer < 0) {
                        liftDownPointer = id;
                        Season1Engine.nativeLift(-1f);
                    } else if (building && !editing && handlePieceTap(x, y)) {
                        // handled
                    } else if (handleSlotTap(x, y)) {
                        // handled
                    } else if (x < getWidth() * 0.5f && stickPointer < 0) {
                        stickPointer = id;
                        stickActive = true;
                        stickX = x;
                        stickY = y;
                        stickKnobX = x;
                        stickKnobY = y;
                        Season1Engine.nativeStick(0, 0);
                    } else if (lookPointer < 0) {
                        lookPointer = id;
                        lookLastX = x;
                        lookLastY = y;
                    }
                    break;
                case MotionEvent.ACTION_MOVE:
                    for (int i = 0; i < e.getPointerCount(); i++) {
                        int pid = e.getPointerId(i);
                        float px = e.getX(i), py = e.getY(i);
                        if (pid == stickPointer) {
                            float dx = px - stickX, dy = py - stickY;
                            float len = (float) Math.hypot(dx, dy);
                            if (len > range) {
                                dx = dx * range / len;
                                dy = dy * range / len;
                            }
                            stickKnobX = stickX + dx;
                            stickKnobY = stickY + dy;
                            Season1Engine.nativeStick(dx / range, dy / range);
                        } else if (pid == lookPointer) {
                            if (!Float.isNaN(lookLastX)) {
                                Season1Engine.nativeLook((px - lookLastX) * 1.4f, (py - lookLastY) * 1.4f);
                            }
                            lookLastX = px;
                            lookLastY = py;
                        }
                    }
                    break;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_POINTER_UP:
                    if (id == stickPointer) {
                        stickPointer = -1;
                        stickActive = false;
                        Season1Engine.nativeStick(0, 0);
                    } else if (id == lookPointer) {
                        lookPointer = -1;
                        lookLastX = Float.NaN;
                    } else if (id == firePointer) {
                        firePointer = -1;
                        Season1Engine.nativeFire(0);
                    } else if (id == jumpPointer) {
                        jumpPointer = -1;
                        Season1Engine.nativeKey("Space", false);
                    } else if (id == aimPointer) {
                        aimPointer = -1;
                        Season1Engine.nativeAim(false);
                    } else if (id == usePointer) {
                        usePointer = -1;
                        Season1Engine.nativeKey("KeyE", false);
                    } else if (id == reloadPointer) {
                        reloadPointer = -1;
                        Season1Engine.nativeKey("KeyR", false);
                    } else if (id == liftUpPointer) {
                        liftUpPointer = -1;
                        Season1Engine.nativeLift(0f);
                    } else if (id == liftDownPointer) {
                        liftDownPointer = -1;
                        Season1Engine.nativeLift(0f);
                    }
                    break;
                case MotionEvent.ACTION_CANCEL:
                    stickPointer = -1;
                    lookPointer = -1;
                    firePointer = -1;
                    jumpPointer = -1;
                    aimPointer = -1;
                    usePointer = -1;
                    reloadPointer = -1;
                    liftUpPointer = -1;
                    liftDownPointer = -1;
                    crouching = false;
                    sprinting = false;
                    stickActive = false;
                    lookLastX = Float.NaN;
                    Season1Engine.nativeStick(0, 0);
                    Season1Engine.nativeLift(0f);
                    Season1Engine.nativeFire(2);
                    Season1Engine.nativeAim(false);
                    Season1Engine.nativeKey("Space", false);
                    Season1Engine.nativeKey("KeyE", false);
                    Season1Engine.nativeKey("KeyR", false);
                    Season1Engine.nativeKey("ControlLeft", false);
                    Season1Engine.nativeKey("ShiftLeft", false);
                    break;
            }
            invalidate();
            return true;
        }

        private boolean handlePieceTap(float x, float y) {
            for (int i = 0; i < pieceRects.length; i++) {
                if (pieceRects[i].contains(x, y)) {
                    tapKey(pieceKeys[i]);
                    return true;
                }
            }
            return false;
        }

        private boolean handleSlotTap(float x, float y) {
            for (int i = 0; i < slotRects.length; i++) {
                if (slotRects[i].contains(x, y)) {
                    tapKey(i == 0 ? "KeyF" : "Digit" + i);
                    return true;
                }
            }
            return false;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            // Subtle center crosshair
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(Color.argb(210, 255, 255, 255));
            canvas.drawCircle(getWidth() * 0.5f, getHeight() * 0.5f, 4f, paint);

            paint.setStrokeWidth(3);
            drawButton(canvas, fire, "FIRE", false);
            drawButton(canvas, jump, "JUMP", false);
            drawButton(canvas, aim, editing ? "RESET" : "AIM", false);
            drawButton(canvas, use, "USE", false);
            drawButton(canvas, reload, editing ? "ROT" : "R", false);
            drawButton(canvas, crouch, "CROUCH", crouching);
            drawButton(canvas, sprint, "SPRINT", sprinting);
            drawButton(canvas, build, editing ? "CANCEL" : "BUILD", building);
            drawButton(canvas, edit, editing ? "OK" : "EDIT", editing);
            if (airborne) {
                drawButton(canvas, liftUp, "UP", liftUpPointer >= 0);
                drawButton(canvas, liftDown, "DOWN", liftDownPointer >= 0);
            }
            if (building && !editing) {
                for (int i = 0; i < pieceRects.length; i++) {
                    drawButton(canvas, pieceRects[i], pieceLabels[i], false);
                }
            }
            for (int i = 0; i < slotRects.length; i++) {
                drawButton(canvas, slotRects[i], slotLabels[i], i == activeSlot);
            }
            if (stickActive) {
                paint.setStyle(Paint.Style.STROKE);
                paint.setColor(Color.argb(120, 255, 255, 255));
                stickBase.set(stickX - range, stickY - range, stickX + range, stickY + range);
                canvas.drawOval(stickBase, paint);
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(Color.argb(140, 255, 255, 255));
                canvas.drawCircle(stickKnobX, stickKnobY, range * 0.38f, paint);
            }
        }

        private void drawButton(Canvas canvas, RectF r, String label, boolean active) {
            if (active) {
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(Color.argb(95, 56, 189, 248));
                canvas.drawRoundRect(r, 12, 12, paint);
            }
            paint.setStyle(Paint.Style.STROKE);
            paint.setColor(active ? Color.argb(230, 125, 211, 252) : Color.argb(140, 255, 255, 255));
            canvas.drawRoundRect(r, 12, 12, paint);
            if (label == null || label.isEmpty()) return;
            paint.setStyle(Paint.Style.FILL);
            paint.setTextAlign(Paint.Align.CENTER);
            paint.setTextSize(r.height() * 0.28f);
            paint.setColor(Color.WHITE);
            canvas.drawText(label, r.centerX(), r.centerY() + paint.getTextSize() * 0.35f, paint);
        }
    }
}
