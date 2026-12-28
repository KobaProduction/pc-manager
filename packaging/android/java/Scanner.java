package com.kobaproduction.remote;

import android.app.Dialog;
import android.hardware.Camera;
import android.graphics.ImageFormat;
import android.os.*;
import android.view.*;
import android.widget.*;
import java.util.function.Consumer;
import java.io.IOException;

@SuppressWarnings("deprecation")
final class Scanner implements SurfaceHolder.Callback {
    private static native String decode(byte[] yuv,int width,int height);
    private final MainActivity host;
    private final Consumer<String> callback;
    private final HandlerThread thread=new HandlerThread("pairing-camera");
    private Handler worker;
    private Camera camera;
    private Dialog window;
    private volatile boolean closed;
    private long next;

    Scanner(MainActivity host,Consumer<String> callback){
        this.host=host;
        this.callback=callback;
    }
    void open(){
        thread.start();
        worker=new Handler(thread.getLooper());
        window=new Dialog(host,android.R.style.Theme_Material_NoActionBar);
        FrameLayout layout=new FrameLayout(host);
        SurfaceView preview=new SurfaceView(host);
        preview.getHolder().addCallback(this);
        layout.addView(preview,-1,-1);
        Button cancel=new Button(host);
        cancel.setText(host.localized.getString(R.string.cancel_scan));
        cancel.setOnClickListener(v->close());
        layout.addView(cancel,new FrameLayout.LayoutParams(-1,-2,Gravity.BOTTOM));
        window.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        window.setContentView(layout);
        window.setOnDismissListener(d->close());
        window.show();
    }
    @Override public void surfaceCreated(SurfaceHolder holder){worker.post(()->start(holder));}
    @Override public void surfaceChanged(SurfaceHolder h,int format,int w,int height){}
    @Override public void surfaceDestroyed(SurfaceHolder holder){close();}
    private void start(SurfaceHolder holder){
        if(closed)return;
        try{
            camera=Camera.open();
            Camera.Parameters params=camera.getParameters();
            Camera.Size size=null;
            for(Camera.Size option:params.getSupportedPreviewSizes()){
                int pixels=option.width*option.height;
                if(pixels<=1280*720 && (size==null || pixels>size.width*size.height))size=option;
            }
            if(size==null){finish(null);return;}
            if(params.getSupportedFocusModes().contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE))
                params.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
            int w=size.width,h=size.height;
            params.setPreviewSize(w,h);
            params.setPreviewFormat(ImageFormat.NV21);
            camera.setParameters(params);
            int rotation=host.getWindowManager().getDefaultDisplay().getRotation();
            Camera.CameraInfo info=new Camera.CameraInfo();
            Camera.getCameraInfo(0,info);
            camera.setDisplayOrientation((info.orientation-rotation*90+360)%360);
            camera.setPreviewDisplay(holder);
            camera.setPreviewCallback((frame,cam)->{
                if(closed || frame==null || SystemClock.elapsedRealtime()<next)return;
                next=SystemClock.elapsedRealtime()+240;
                String value=decode(frame,w,h);
                if(value!=null)finish(value);
            });
            camera.startPreview();
        }catch(IOException|RuntimeException e){finish(null);}
    }
    private void finish(String value){
        host.runOnUiThread(()->{
            if(closed)return;
            close();
            callback.accept(value);
        });
    }
    void close(){
        if(closed)return;
        closed=true;
        window.dismiss();
        worker.post(()->{
            if(camera!=null)camera.release();
            thread.quitSafely();
        });
    }
}
