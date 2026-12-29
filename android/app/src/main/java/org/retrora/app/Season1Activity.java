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
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.TextView;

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
    private TouchOverlay touch;
    private boolean started;
    private boolean running;
    private long lastFrameNanos;
    private String playerName = "Player";
    private String token = "";

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        if (getIntent() != null) {
            if (getIntent().hasExtra("name")) playerName = getIntent().getStringExtra("name");
            if (getIntent().hasExtra("token")) token = getIntent().getStringExtra("token");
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
        solo.setText("Play Solo with 49 bots");
        solo.setOnClickListener(v -> {
            String err = Season1Engine.nativeCommand("{\"cmd\":\"solo\",\"bots\":49,\"seed\":" + (1 + (int) (Math.random() * 999_999)) + "}");
            if (err != null) notice.setText(err);
        });
        lobby.addView(solo);
        Button online = new Button(this);
        online.setText("Play Online");
        online.setOnClickListener(v -> {
            if (token == null || token.isEmpty()) {
                notice.setText("Sign in on the Account page to play online.");
                return;
            }
            String err = Season1Engine.nativeCommand("{\"cmd\":\"online\",\"token\":" + jsonString(token) + ",\"mode\":\"solo\",\"fill\":true}");
            notice.setText(err == null ? "Joining the match" : err);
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
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {}

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (width <= 0 || height <= 0) return;
        if (!started) {
            String settings = "{\"name\":" + jsonString(playerName) + ",\"sensitivity\":1.0,\"view_distance\":50000}";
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
            lastFrameNanos = 0;
            Choreographer.getInstance().postFrameCallback(this);
        } else {
            Season1Engine.nativeResize(width, height);
        }
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        running = false;
        Choreographer.getInstance().removeFrameCallback(this);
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
        int state = Season1Engine.nativeFrame(dt);
        if (state == 1) {
            lobby.setVisibility(View.VISIBLE);
            touch.setVisibility(View.GONE);
        } else if (state == 2) {
            lobby.setVisibility(View.GONE);
            touch.setVisibility(View.VISIBLE);
        } else if (state < 0) {
            running = false;
            String why = Season1Engine.nativeQuery("error");
            notice.setText(why.isEmpty() ? "The game stopped." : why);
            lobby.setVisibility(View.VISIBLE);
            touch.setVisibility(View.GONE);
            return;
        } else {
            lobby.setVisibility(View.GONE);
            touch.setVisibility(View.GONE);
            String loading = Season1Engine.nativeQuery("loading");
            if (notice != null && loading != null) notice.setText(loading);
        }
        Choreographer.getInstance().postFrameCallback(this);
    }

    @Override
    protected void onDestroy() {
        running = false;
        Choreographer.getInstance().removeFrameCallback(this);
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

    /** Move stick on the left half, look drag on the right, action buttons on the right edge. */
    private static final class TouchOverlay extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF stickBase = new RectF();
        private float stickX, stickY, stickKnobX, stickKnobY;
        private boolean stickActive;
        private float lookLastX = Float.NaN, lookLastY = Float.NaN;
        private final float range;
        private int stickPointer = -1, lookPointer = -1, firePointer = -1;
        private int jumpPointer = -1, aimPointer = -1, usePointer = -1, reloadPointer = -1;
        private final RectF fire = new RectF(), jump = new RectF(), aim = new RectF(), use = new RectF(), reload = new RectF();

        TouchOverlay(Season1Activity host) {
            super(host);
            range = host.dp(60);
            setWillNotDraw(false);
        }

        @Override
        protected void onSizeChanged(int w, int h, int oldw, int oldh) {
            float u = h / 100f;
            fire.set(w - 32 * u, h - 62 * u, w - 12 * u, h - 42 * u);
            jump.set(w - 20 * u, h - 40 * u, w - 4 * u, h - 24 * u);
            aim.set(w - 48 * u, h - 74 * u, w - 32 * u, h - 58 * u);
            use.set(w - 48 * u, h - 52 * u, w - 32 * u, h - 40 * u);
            reload.set(w - 64 * u, h - 64 * u, w - 48 * u, h - 52 * u);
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
                    stickActive = false;
                    lookLastX = Float.NaN;
                    Season1Engine.nativeStick(0, 0);
                    Season1Engine.nativeFire(2);
                    Season1Engine.nativeAim(false);
                    Season1Engine.nativeKey("Space", false);
                    Season1Engine.nativeKey("KeyE", false);
                    Season1Engine.nativeKey("KeyR", false);
                    break;
            }
            invalidate();
            return true;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(3);
            paint.setColor(Color.argb(120, 255, 255, 255));
            drawButton(canvas, fire, "FIRE");
            drawButton(canvas, jump, "JUMP");
            drawButton(canvas, aim, "AIM");
            drawButton(canvas, use, "USE");
            drawButton(canvas, reload, "R");
            if (stickActive) {
                stickBase.set(stickX - range, stickY - range, stickX + range, stickY + range);
                canvas.drawOval(stickBase, paint);
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(Color.argb(140, 255, 255, 255));
                canvas.drawCircle(stickKnobX, stickKnobY, range * 0.38f, paint);
            }
        }

        private void drawButton(Canvas canvas, RectF r, String label) {
            paint.setStyle(Paint.Style.STROKE);
            paint.setColor(Color.argb(140, 255, 255, 255));
            canvas.drawRoundRect(r, 12, 12, paint);
            paint.setStyle(Paint.Style.FILL);
            paint.setTextAlign(Paint.Align.CENTER);
            paint.setTextSize(r.height() * 0.28f);
            paint.setColor(Color.WHITE);
            canvas.drawText(label, r.centerX(), r.centerY() + paint.getTextSize() * 0.35f, paint);
        }
    }
}
