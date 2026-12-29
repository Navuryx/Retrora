package org.retrora.app;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.os.Message;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.webkit.PermissionRequest;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Retrora for Android, the companion app: the account portal (sign in, two-factor, Discord, friends' codes), the browser game at
 * /play/, and the site, in one window with a bar of three buttons. Pages on retrora.org stay in the app; anything else (Discord's
 * sign-in page, downloads) opens in the phone's browser, and the portal notices the Discord sign-in by itself (it polls).
 */
public class MainActivity extends Activity {
    static final String SITE = "https://retrora.org";
    static final String ACCOUNT = SITE + "/portal/";
    static final String PLAY = SITE + "/play/";
    static final String WINTERFEST = SITE + "/play/28.01/";
    private static final int VOICE_PERMISSION = 100;

    private WebView web;
    private PermissionRequest microphoneRequest;
    private FrameLayout fullscreenHolder;
    private View fullscreenView;
    private WebChromeClient.CustomViewCallback fullscreenDone;
    private LinearLayout bar;
    private TextView[] tabs;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().setStatusBarColor(Color.BLACK);
        getWindow().setNavigationBarColor(Color.BLACK);

        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setBackgroundColor(Color.BLACK);

        web = new WebView(this);
        column.addView(web, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
        bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setBackgroundColor(Color.rgb(16, 18, 28));
        String[] names = {"Account", "Play", "Season 1", "Winterfest", "Retrora.org"};
        String[] urls = {ACCOUNT, PLAY, null, WINTERFEST, SITE + "/"};
        tabs = new TextView[names.length];
        for (int i = 0; i < names.length; i++) {
            TextView tab = new TextView(this);
            tab.setText(names[i]);
            tab.setTextColor(Color.WHITE);
            tab.setTextSize(15);
            tab.setTypeface(Typeface.DEFAULT_BOLD);
            tab.setGravity(Gravity.CENTER);
            int pad = dp(14);
            tab.setPadding(0, pad, 0, pad);
            final String url = urls[i];
            if (url == null) {
                tab.setOnClickListener(v -> openSeason1());
            } else {
                tab.setOnClickListener(v -> web.loadUrl(url));
            }
            tabs[i] = tab;
            bar.addView(tab, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        }
        column.addView(bar, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        // Retrora Manual Update shows its version (the owner, 2026-11-06: "the manual update launcher must show version"): it
        // never updates itself, so the player compares this with the downloads page. A tap opens that page.
        if (!BuildConfig.REMOTE_UPDATES) {
            TextView version = new TextView(this);
            version.setText("Retrora Manual Update · version " + BuildConfig.VERSION_NAME);
            version.setTextColor(Color.rgb(154, 160, 184));
            version.setTextSize(12);
            version.setGravity(Gravity.CENTER);
            version.setBackgroundColor(Color.rgb(16, 18, 28));
            version.setPadding(0, 0, 0, dp(8));
            version.setOnClickListener(v -> startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(SITE + "/downloads#android"))));
            column.addView(version, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }

        fullscreenHolder = new FrameLayout(this);
        fullscreenHolder.setBackgroundColor(Color.BLACK);
        fullscreenHolder.setVisibility(View.GONE);
        FrameLayout root = new FrameLayout(this);
        root.addView(column);
        root.addView(fullscreenHolder);
        setContentView(root);
        // Android 15 draws every app edge to edge: keep the page and the bar clear of the status and navigation bars.
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            int left, top, right, bottom;
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                left = bars.left; top = bars.top; right = bars.right; bottom = bars.bottom;
            } else {
                left = insets.getSystemWindowInsetLeft(); top = insets.getSystemWindowInsetTop();
                right = insets.getSystemWindowInsetRight(); bottom = insets.getSystemWindowInsetBottom();
            }
            column.setPadding(left, top, right, bottom);
            return insets;
        });

        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setDatabaseEnabled(true);
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setJavaScriptCanOpenWindowsAutomatically(true);
        settings.setSupportMultipleWindows(true);
        settings.setUserAgentString(settings.getUserAgentString() + " RetroraAndroid/" + BuildConfig.VERSION_NAME);
        web.setBackgroundColor(Color.BLACK);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri url = request.getUrl();
                if (isOurs(url)) return false;
                openOutside(url);
                return true;
            }

            @Override
            public void onPageStarted(WebView view, String url, android.graphics.Bitmap favicon) {
                showWhere(url);
            }
        });
        web.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onPermissionRequest(PermissionRequest request) {
                Uri origin = request.getOrigin();
                boolean gameOrigin = "https".equals(origin.getScheme()) && "retrora.org".equals(origin.getHost())
                        && (origin.getPort() == -1 || origin.getPort() == 443);
                boolean audio = java.util.Arrays.asList(request.getResources()).contains(PermissionRequest.RESOURCE_AUDIO_CAPTURE);
                if (!gameOrigin || !audio || !isGamePage() || microphoneRequest != null) {
                    request.deny();
                } else if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                    request.grant(new String[] {PermissionRequest.RESOURCE_AUDIO_CAPTURE});
                } else {
                    microphoneRequest = request;
                    requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, VOICE_PERMISSION);
                }
            }

            @Override
            public void onPermissionRequestCanceled(PermissionRequest request) {
                if (microphoneRequest == request) microphoneRequest = null;
            }

            // The portal opens Discord's sign-in with window.open: the new window's first real address goes to the browser.
            @Override
            public boolean onCreateWindow(WebView view, boolean isDialog, boolean isUserGesture, Message resultMsg) {
                WebView popup = new WebView(MainActivity.this);
                popup.setWebViewClient(new WebViewClient() {
                    @Override
                    public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest request) {
                        Uri url = request.getUrl();
                        if (isOurs(url)) web.loadUrl(url.toString());
                        else openOutside(url);
                        v.destroy();
                        return true;
                    }
                });
                WebView.WebViewTransport transport = (WebView.WebViewTransport) resultMsg.obj;
                transport.setWebView(popup);
                resultMsg.sendToTarget();
                return true;
            }

            // The game's fullscreen button.
            @Override
            public void onShowCustomView(View view, CustomViewCallback callback) {
                if (fullscreenView != null) { callback.onCustomViewHidden(); return; }
                fullscreenView = view;
                fullscreenDone = callback;
                fullscreenHolder.addView(view, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
                fullscreenHolder.setVisibility(View.VISIBLE);
                hideSystemBars(true);
            }

            @Override
            public void onHideCustomView() {
                leaveFullscreen();
            }
        });

        Uri opened = getIntent() != null ? getIntent().getData() : null;
        if (saved != null) web.restoreState(saved);
        else web.loadUrl(opened != null && isOurs(opened) ? opened.toString() : ACCOUNT);
        Updater.check(this);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        Uri opened = intent.getData();
        if (opened != null && isOurs(opened)) web.loadUrl(opened.toString());
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        web.saveState(out);
    }

    private boolean isGamePage() {
        String url = web.getUrl();
        return url != null && url.startsWith(PLAY);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode != VOICE_PERMISSION || microphoneRequest == null) return;
        PermissionRequest request = microphoneRequest;
        microphoneRequest = null;
        if (isGamePage() && grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
            request.grant(new String[] {PermissionRequest.RESOURCE_AUDIO_CAPTURE});
        } else {
            request.deny();
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        web.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        web.onResume();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (fullscreenView != null) leaveFullscreen();
        else if (web.canGoBack()) web.goBack();
        else super.onBackPressed();
    }

    static boolean isOurs(Uri url) {
        String host = url.getHost();
        String scheme = url.getScheme();
        if (host == null || scheme == null) return "about".equals(scheme);
        return "https".equals(scheme) && (host.equals("retrora.org") || host.endsWith(".retrora.org"));
    }

    void openOutside(Uri url) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, url));
        } catch (Exception ignored) {
            // No browser: nothing to hand it to.
        }
    }

    /** The tab for the page that is open, and the screen kept on while the game is. */
    private void showWhere(String url) {
        boolean playing = url != null && url.startsWith(PLAY);
        boolean winterfest = url != null && url.startsWith(WINTERFEST);
        boolean account = url != null && url.startsWith(ACCOUNT);
        for (int i = 0; i < tabs.length; i++) {
            boolean on = (i == 0 && account) || (i == 1 && playing && !winterfest) || (i == 3 && winterfest)
                    || (i == 4 && !account && !playing);
            tabs[i].setTextColor(on ? Color.rgb(255, 214, 64) : Color.WHITE);
        }
        if (playing) getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        else getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    }

    private void leaveFullscreen() {
        if (fullscreenView == null) return;
        fullscreenHolder.removeView(fullscreenView);
        fullscreenHolder.setVisibility(View.GONE);
        fullscreenView = null;
        if (fullscreenDone != null) fullscreenDone.onCustomViewHidden();
        fullscreenDone = null;
        hideSystemBars(false);
    }

    @SuppressWarnings("deprecation")
    private void hideSystemBars(boolean hide) {
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller == null) return;
            if (hide) {
                controller.hide(WindowInsets.Type.systemBars());
                controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            } else {
                controller.show(WindowInsets.Type.systemBars());
            }
        } else {
            getWindow().getDecorView().setSystemUiVisibility(hide
                    ? View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                    : 0);
        }
        bar.setVisibility(hide ? View.GONE : View.VISIBLE);
    }

    private void openSeason1() {
        Intent intent = new Intent(this, Season1Activity.class);
        String current = web.getUrl();
        if (current != null && isOurs(Uri.parse(current))) {
            web.evaluateJavascript(
                    "(function(){try{return JSON.stringify({token:localStorage.getItem('retrora.access')||'',name:localStorage.getItem('retrora.user')||''});}catch(e){return '{}';}})()",
                    raw -> {
                        try {
                            String json = raw == null || "null".equals(raw) ? "{}" : new org.json.JSONTokener(raw).nextValue().toString();
                            org.json.JSONObject obj = new org.json.JSONObject(json);
                            String tok = obj.optString("token", "");
                            String user = obj.optString("name", "");
                            if (!tok.isEmpty()) intent.putExtra("token", tok);
                            if (!user.isEmpty()) intent.putExtra("name", user);
                        } catch (Exception ignored) {}
                        startActivity(intent);
                    });
        } else {
            startActivity(intent);
        }
    }

    int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
