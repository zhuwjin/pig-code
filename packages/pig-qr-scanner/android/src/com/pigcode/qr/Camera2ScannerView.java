package com.pigcode.qr;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.ImageFormat;
import android.graphics.Matrix;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.SurfaceTexture;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CameraMetadata;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.MeteringRectangle;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Size;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.TextureView;
import android.view.WindowManager;

import java.nio.ByteBuffer;
import java.util.Arrays;

/**
 * Hardware-accelerated Android Camera2 viewfinder for Pig Code QR scanning.
 *
 * <p>Selects a rear logical multi-camera when available (API 28+) so the
 * device HAL handles close-range macro/ultrawide switching automatically, or
 * falls back to the standard wide back camera (never telephoto). Extracts the
 * Y luminance plane from {@link ImageFormat#YUV_420_888} on a background
 * thread for zero-GMS Rust decoding.
 */
public final class Camera2ScannerView extends TextureView implements TextureView.SurfaceTextureListener {

    public interface Callback {
        void onLumaFrame(byte[] luma, int width, int height);
        void onError(String message);
    }

    private static final int TARGET_LONG_EDGE = 1280;
    private static final int TARGET_ANALYSIS_LONG_EDGE = 960;
    private static final long MIN_FRAME_INTERVAL_NS = 150_000_000L; // 150 ms

    private volatile Callback callback;
    private volatile boolean active = true;
    private volatile boolean torch = false;
    private volatile boolean released = false;

    private final Object lock = new Object();
    private HandlerThread backgroundThread;
    private Handler backgroundHandler;
    private CameraDevice cameraDevice;
    private CameraCaptureSession captureSession;
    private CaptureRequest.Builder previewBuilder;
    private ImageReader imageReader;
    private Surface previewSurface;

    private String selectedCameraId;
    private int sensorOrientation = 90;
    private int afMode = CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE;
    private Rect activeSensorArray;
    private int maxAfRegions = 0;
    private int maxAeRegions = 0;
    private Size previewSize = new Size(1280, 720);
    private Size analysisSize = new Size(960, 720);
    private long lastFrameNs = 0L;
    private byte[] reusableLuma;

    public Camera2ScannerView(Context context) {
        super(context);
        setSurfaceTextureListener(this);
    }

    public void setCallback(Callback cb) {
        this.callback = cb;
    }

    public void setActive(boolean value) {
        this.active = value;
    }

    public void setTorch(boolean value) {
        this.torch = value;
        synchronized (lock) {
            if (previewBuilder != null && captureSession != null) {
                try {
                    previewBuilder.set(
                        CaptureRequest.FLASH_MODE,
                        value ? CaptureRequest.FLASH_MODE_TORCH : CaptureRequest.FLASH_MODE_OFF
                    );
                    captureSession.setRepeatingRequest(previewBuilder.build(), null, backgroundHandler);
                } catch (Exception ignored) {
                }
            }
        }
    }

    public void release() {
        released = true;
        active = false;
        closeCamera();
        stopBackgroundThread();
    }

    @Override
    protected void onDetachedFromWindow() {
        closeCamera();
        stopBackgroundThread();
        super.onDetachedFromWindow();
    }

    @Override
    public void onSurfaceTextureAvailable(SurfaceTexture surface, int width, int height) {
        if (released) return;
        startBackgroundThread();
        openCamera(width, height);
    }

    @Override
    public void onSurfaceTextureSizeChanged(SurfaceTexture surface, int width, int height) {
        configureTransform(width, height);
    }

    @Override
    public boolean onSurfaceTextureDestroyed(SurfaceTexture surface) {
        closeCamera();
        stopBackgroundThread();
        return true;
    }

    @Override
    public void onSurfaceTextureUpdated(SurfaceTexture surface) {
        // No-op: frames are delivered via ImageReader on background thread.
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (event.getAction() == MotionEvent.ACTION_UP) {
            triggerTapToFocus(event.getX(), event.getY());
            return true;
        }
        return true;
    }

    private void startBackgroundThread() {
        synchronized (lock) {
            if (backgroundThread != null) return;
            backgroundThread = new HandlerThread("pig-camera2");
            backgroundThread.start();
            backgroundHandler = new Handler(backgroundThread.getLooper());
        }
    }

    private void stopBackgroundThread() {
        HandlerThread thread;
        synchronized (lock) {
            thread = backgroundThread;
            backgroundThread = null;
            backgroundHandler = null;
        }
        if (thread != null) {
            thread.quitSafely();
            try {
                thread.join(500);
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
        }
    }

    @SuppressLint("MissingPermission")
    private void openCamera(final int viewWidth, final int viewHeight) {
        final CameraManager manager = (CameraManager) getContext().getSystemService(Context.CAMERA_SERVICE);
        if (manager == null) {
            emitError("CameraManager unavailable");
            return;
        }

        try {
            selectedCameraId = selectBestBackCamera(manager);
            if (selectedCameraId == null) {
                emitError("No camera found on device");
                return;
            }
            CameraCharacteristics chars = manager.getCameraCharacteristics(selectedCameraId);
            Integer orient = chars.get(CameraCharacteristics.SENSOR_ORIENTATION);
            sensorOrientation = orient != null ? orient : 90;
            activeSensorArray = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE);
            Integer afReg = chars.get(CameraCharacteristics.CONTROL_MAX_REGIONS_AF);
            Integer aeReg = chars.get(CameraCharacteristics.CONTROL_MAX_REGIONS_AE);
            maxAfRegions = afReg != null ? afReg : 0;
            maxAeRegions = aeReg != null ? aeReg : 0;
            afMode = selectBestAfMode(chars);

            StreamConfigurationMap map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
            if (map == null) {
                emitError("Camera stream configuration unavailable");
                return;
            }

            Size[] previewChoices = map.getOutputSizes(SurfaceTexture.class);
            Size[] yuvChoices = map.getOutputSizes(ImageFormat.YUV_420_888);
            previewSize = chooseOptimalSize(previewChoices, viewWidth, viewHeight, TARGET_LONG_EDGE);
            analysisSize = chooseOptimalSize(yuvChoices, viewWidth, viewHeight, TARGET_ANALYSIS_LONG_EDGE);

            post(new Runnable() {
                @Override
                public void run() {
                    configureTransform(getWidth() > 0 ? getWidth() : viewWidth, getHeight() > 0 ? getHeight() : viewHeight);
                }
            });

            Handler handler;
            synchronized (lock) {
                handler = backgroundHandler;
            }
            if (handler == null || released) return;

            manager.openCamera(selectedCameraId, new CameraDevice.StateCallback() {
                @Override
                public void onOpened(CameraDevice camera) {
                    synchronized (lock) {
                        if (released) {
                            camera.close();
                            return;
                        }
                        cameraDevice = camera;
                    }
                    createCaptureSession();
                }

                @Override
                public void onDisconnected(CameraDevice camera) {
                    closeCamera();
                }

                @Override
                public void onError(CameraDevice camera, int error) {
                    closeCamera();
                    emitError("Camera2 device error (" + error + ")");
                }
            }, handler);
        } catch (SecurityException se) {
            emitError("Camera permission not granted");
        } catch (Exception e) {
            emitError("Camera2 open failed: " + e.getMessage());
        }
    }

    private void createCaptureSession() {
        SurfaceTexture texture = getSurfaceTexture();
        if (texture == null || released) return;
        texture.setDefaultBufferSize(previewSize.getWidth(), previewSize.getHeight());

        final Surface pSurface = new Surface(texture);
        final ImageReader reader = ImageReader.newInstance(
            analysisSize.getWidth(),
            analysisSize.getHeight(),
            ImageFormat.YUV_420_888,
            2
        );

        Handler handler;
        CameraDevice device;
        synchronized (lock) {
            handler = backgroundHandler;
            device = cameraDevice;
            if (device == null || handler == null || released) {
                pSurface.release();
                reader.close();
                return;
            }
            previewSurface = pSurface;
            imageReader = reader;
        }

        reader.setOnImageAvailableListener(new ImageReader.OnImageAvailableListener() {
            @Override
            public void onImageAvailable(ImageReader r) {
                Image image = null;
                try {
                    image = r.acquireLatestImage();
                    if (image == null || !active || released) return;
                    long now = System.nanoTime();
                    if (now - lastFrameNs < MIN_FRAME_INTERVAL_NS) return;
                    lastFrameNs = now;

                    Callback cb = callback;
                    if (cb == null) return;

                    int w = image.getWidth();
                    int h = image.getHeight();
                    byte[] luma = extractLumaPlane(image, w, h);
                    if (luma != null) {
                        cb.onLumaFrame(luma, w, h);
                    }
                } catch (Exception ignored) {
                } finally {
                    if (image != null) {
                        image.close();
                    }
                }
            }
        }, handler);

        try {
            final CaptureRequest.Builder builder = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
            builder.addTarget(pSurface);
            builder.addTarget(reader.getSurface());
            builder.set(CaptureRequest.CONTROL_MODE, CameraMetadata.CONTROL_MODE_AUTO);
            builder.set(CaptureRequest.CONTROL_AF_MODE, afMode);
            builder.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
            builder.set(
                CaptureRequest.FLASH_MODE,
                torch ? CaptureRequest.FLASH_MODE_TORCH : CaptureRequest.FLASH_MODE_OFF
            );

            device.createCaptureSession(
                Arrays.asList(pSurface, reader.getSurface()),
                new CameraCaptureSession.StateCallback() {
                    @Override
                    public void onConfigured(CameraCaptureSession session) {
                        synchronized (lock) {
                            if (released || cameraDevice == null) {
                                session.close();
                                return;
                            }
                            captureSession = session;
                            previewBuilder = builder;
                            try {
                                session.setRepeatingRequest(builder.build(), null, backgroundHandler);
                            } catch (Exception e) {
                                emitError("Camera2 preview start failed: " + e.getMessage());
                            }
                        }
                    }

                    @Override
                    public void onConfigureFailed(CameraCaptureSession session) {
                        emitError("Camera2 capture session configuration failed");
                    }
                },
                handler
            );
        } catch (Exception e) {
            emitError("Camera2 session setup failed: " + e.getMessage());
        }
    }

    private void triggerTapToFocus(float tapX, float tapY) {
        int vw = getWidth();
        int vh = getHeight();
        if (vw <= 0 || vh <= 0 || activeSensorArray == null) return;

        synchronized (lock) {
            if (captureSession == null || previewBuilder == null || backgroundHandler == null) return;
            try {
                float nx = clamp01(tapX / (float) vw);
                float ny = clamp01(tapY / (float) vh);
                // Map view normalized coords into sensor active array coords.
                float sx;
                float sy;
                switch (sensorOrientation) {
                    case 90:
                        sx = ny;
                        sy = 1.0f - nx;
                        break;
                    case 270:
                        sx = 1.0f - ny;
                        sy = nx;
                        break;
                    case 180:
                        sx = 1.0f - nx;
                        sy = 1.0f - ny;
                        break;
                    default:
                        sx = nx;
                        sy = ny;
                        break;
                }
                int cx = activeSensorArray.left + (int) (sx * activeSensorArray.width());
                int cy = activeSensorArray.top + (int) (sy * activeSensorArray.height());
                int halfW = Math.max(40, activeSensorArray.width() / 10);
                int halfH = Math.max(40, activeSensorArray.height() / 10);
                Rect focusRect = new Rect(
                    Math.max(activeSensorArray.left, cx - halfW),
                    Math.max(activeSensorArray.top, cy - halfH),
                    Math.min(activeSensorArray.right, cx + halfW),
                    Math.min(activeSensorArray.bottom, cy + halfH)
                );
                MeteringRectangle[] regions = new MeteringRectangle[] {
                    new MeteringRectangle(focusRect, MeteringRectangle.METERING_WEIGHT_MAX - 100)
                };

                if (maxAfRegions > 0) {
                    previewBuilder.set(CaptureRequest.CONTROL_AF_REGIONS, regions);
                }
                if (maxAeRegions > 0) {
                    previewBuilder.set(CaptureRequest.CONTROL_AE_REGIONS, regions);
                }
                previewBuilder.set(CaptureRequest.CONTROL_AF_TRIGGER, CameraMetadata.CONTROL_AF_TRIGGER_START);
                captureSession.capture(previewBuilder.build(), null, backgroundHandler);
                previewBuilder.set(CaptureRequest.CONTROL_AF_TRIGGER, CameraMetadata.CONTROL_AF_TRIGGER_IDLE);
                captureSession.setRepeatingRequest(previewBuilder.build(), null, backgroundHandler);
            } catch (Exception ignored) {
            }
        }
    }

    private void closeCamera() {
        CameraCaptureSession session;
        CameraDevice device;
        ImageReader reader;
        Surface surface;
        synchronized (lock) {
            session = captureSession;
            captureSession = null;
            previewBuilder = null;
            device = cameraDevice;
            cameraDevice = null;
            reader = imageReader;
            imageReader = null;
            surface = previewSurface;
            previewSurface = null;
        }
        try { if (session != null) session.close(); } catch (Exception ignored) {}
        try { if (device != null) device.close(); } catch (Exception ignored) {}
        try { if (reader != null) reader.close(); } catch (Exception ignored) {}
        try { if (surface != null) surface.release(); } catch (Exception ignored) {}
    }

    private byte[] extractLumaPlane(Image image, int width, int height) {
        Image.Plane[] planes = image.getPlanes();
        if (planes == null || planes.length == 0) return null;
        Image.Plane yPlane = planes[0];
        ByteBuffer buffer = yPlane.getBuffer();
        int rowStride = yPlane.getRowStride();
        int pixelStride = yPlane.getPixelStride();
        int needed = width * height;
        if (reusableLuma == null || reusableLuma.length != needed) {
            reusableLuma = new byte[needed];
        }
        if (pixelStride == 1 && rowStride == width) {
            buffer.get(reusableLuma, 0, needed);
            return reusableLuma;
        }
        byte[] rowBuf = new byte[rowStride];
        for (int row = 0; row < height; row++) {
            int rowStart = row * rowStride;
            int remaining = buffer.capacity() - rowStart;
            if (remaining <= 0) break;
            int toRead = Math.min(rowStride, remaining);
            buffer.position(rowStart);
            buffer.get(rowBuf, 0, toRead);
            int dstRow = row * width;
            if (pixelStride == 1) {
                System.arraycopy(rowBuf, 0, reusableLuma, dstRow, Math.min(width, toRead));
            } else {
                for (int col = 0; col < width; col++) {
                    int idx = col * pixelStride;
                    reusableLuma[dstRow + col] = idx < toRead ? rowBuf[idx] : 0;
                }
            }
        }
        return reusableLuma;
    }

    private void configureTransform(int viewWidth, int viewHeight) {
        if (viewWidth <= 0 || viewHeight <= 0 || previewSize == null) return;
        int displayRotation = 0;
        try {
            WindowManager wm = (WindowManager) getContext().getSystemService(Context.WINDOW_SERVICE);
            if (wm != null && wm.getDefaultDisplay() != null) {
                displayRotation = wm.getDefaultDisplay().getRotation();
            }
        } catch (Exception ignored) {
        }

        Matrix matrix = new Matrix();
        RectF viewRect = new RectF(0, 0, viewWidth, viewHeight);
        // Preview buffer is landscape (width > height); compute effective displayed size.
        boolean rotated90 = (displayRotation == Surface.ROTATION_0 || displayRotation == Surface.ROTATION_180)
            ? (sensorOrientation == 90 || sensorOrientation == 270)
            : (sensorOrientation == 0 || sensorOrientation == 180);
        float bufW = rotated90 ? previewSize.getHeight() : previewSize.getWidth();
        float bufH = rotated90 ? previewSize.getWidth() : previewSize.getHeight();

        float centerX = viewRect.centerX();
        float centerY = viewRect.centerY();

        // Center-crop scale so the camera fills the TextureView with zero distortion.
        float scaleX = (float) viewWidth / bufW;
        float scaleY = (float) viewHeight / bufH;
        float fillScale = Math.max(scaleX, scaleY);
        float finalScaleX = (bufW * fillScale) / (float) viewWidth;
        float finalScaleY = (bufH * fillScale) / (float) viewHeight;
        matrix.postScale(finalScaleX, finalScaleY, centerX, centerY);

        if (displayRotation == Surface.ROTATION_90 || displayRotation == Surface.ROTATION_270) {
            matrix.postRotate(90 * (displayRotation - 2), centerX, centerY);
        } else if (displayRotation == Surface.ROTATION_180) {
            matrix.postRotate(180, centerX, centerY);
        }
        setTransform(matrix);
    }

    /**
     * Pick the best rear camera for QR scanning:
     * 1. Rear logical multi-camera (API 28+) so HAL handles close-range macro switch automatically.
     * 2. Rear camera with continuous AF and shortest focal length (standard wide, never telephoto).
     * 3. Any rear camera, else camera 0.
     */
    private static String selectBestBackCamera(CameraManager manager) throws CameraAccessException {
        String[] ids = manager.getCameraIdList();
        if (ids == null || ids.length == 0) return null;

        String logicalMulti = null;
        String bestWideAf = null;
        float bestFocal = Float.MAX_VALUE;
        String firstBack = null;

        for (String id : ids) {
            CameraCharacteristics chars = manager.getCameraCharacteristics(id);
            Integer facing = chars.get(CameraCharacteristics.LENS_FACING);
            if (facing == null || facing != CameraCharacteristics.LENS_FACING_BACK) {
                continue;
            }
            if (firstBack == null) firstBack = id;

            int[] caps = chars.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES);
            if (Build.VERSION.SDK_INT >= 28 && caps != null) {
                for (int cap : caps) {
                    if (cap == CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_LOGICAL_MULTI_CAMERA) {
                        if (logicalMulti == null) logicalMulti = id;
                    }
                }
            }

            boolean hasContinuousAf = selectBestAfMode(chars) == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE;
            float[] focals = chars.get(CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS);
            float focal = (focals != null && focals.length > 0) ? focals[0] : 4.0f;
            if (hasContinuousAf && focal < bestFocal) {
                bestFocal = focal;
                bestWideAf = id;
            }
        }

        if (logicalMulti != null) return logicalMulti;
        if (bestWideAf != null) return bestWideAf;
        return firstBack != null ? firstBack : ids[0];
    }

    private static int selectBestAfMode(CameraCharacteristics chars) {
        int[] modes = chars.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES);
        if (modes == null) return CaptureRequest.CONTROL_AF_MODE_AUTO;
        boolean hasVideo = false;
        boolean hasAuto = false;
        for (int mode : modes) {
            if (mode == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE) {
                return CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE;
            }
            if (mode == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO) hasVideo = true;
            if (mode == CaptureRequest.CONTROL_AF_MODE_AUTO) hasAuto = true;
        }
        if (hasVideo) return CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO;
        return hasAuto ? CaptureRequest.CONTROL_AF_MODE_AUTO : CaptureRequest.CONTROL_AF_MODE_OFF;
    }

    private static Size chooseOptimalSize(Size[] choices, int viewWidth, int viewHeight, int targetLongEdge) {
        if (choices == null || choices.length == 0) return new Size(1280, 720);
        double targetRatio = (viewWidth > 0 && viewHeight > 0)
            ? (double) Math.max(viewWidth, viewHeight) / (double) Math.min(viewWidth, viewHeight)
            : 16.0 / 9.0;

        Size best = choices[0];
        double bestScore = Double.MAX_VALUE;
        for (Size s : choices) {
            int longEdge = Math.max(s.getWidth(), s.getHeight());
            int shortEdge = Math.min(s.getWidth(), s.getHeight());
            if (shortEdge < 480 || longEdge > 1920) continue;
            double ratio = (double) longEdge / (double) shortEdge;
            double ratioDiff = Math.abs(ratio - targetRatio);
            double sizeDiff = Math.abs(longEdge - targetLongEdge) / (double) targetLongEdge;
            double score = ratioDiff * 2.0 + sizeDiff;
            if (score < bestScore) {
                bestScore = score;
                best = s;
            }
        }
        return best;
    }

    private static float clamp01(float v) {
        return Math.max(0.0f, Math.min(1.0f, v));
    }

    private void emitError(String message) {
        Callback cb = callback;
        if (cb != null) {
            try {
                cb.onError(message);
            } catch (Exception ignored) {
            }
        }
    }
}
