package com.kobaproduction.remote;

import android.app.PendingIntent;
import android.content.*;
import android.content.pm.PackageInstaller;
import android.net.Uri;
import android.provider.Settings;
import java.io.*;
import java.util.concurrent.*;

final class AndroidUpdates {
    private final MainActivity host;
    private final UpdateFeed feed;
    private final Runnable changed;
    private final ExecutorService worker=Executors.newSingleThreadExecutor();
    private UpdateFeed.Release release;
    private File file;
    private boolean checked,failed,closed;
    boolean busy;
    final String version;
    AndroidUpdates(MainActivity host,Runnable changed){
        this.host=host;
        this.changed=changed;
        feed=new UpdateFeed(host);
        version=feed.version();
    }
    void automatic(){
        long last=host.preferences.getLong("checked",0);
        if(host.preferences.getBoolean("automatic",true) && System.currentTimeMillis()-last>=86400000L)action();
    }
    void action(){
        if(busy||closed)return;
        if(file!=null && !host.getPackageManager().canRequestPackageInstalls()){
            Intent permission=new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,Uri.parse("package:"+host.getPackageName()));
            try{host.startActivity(permission);}catch(ActivityNotFoundException e){failed=true;changed.run();}
            return;
        }
        busy=true;
        failed=false;
        changed.run();
        UpdateFeed.Release target=release;
        File staged=file;
        worker.execute(()->{
            try{
                if(target==null){
                    UpdateFeed.Release next=feed.check();
                    complete(()->{
                        release=next;
                        checked=true;
                        host.preferences.edit().putLong("checked",System.currentTimeMillis()).apply();
                    });
                }else if(staged==null){
                    File apk=feed.download(target);
                    complete(()->file=apk);
                }else{
                    feed.verify(staged,target);
                    install(staged);
                    complete(()->{});
                }
            }catch(Exception error){complete(()->failed=true);}
        });
    }
    private void complete(Runnable action){
        host.runOnUiThread(()->{
            if(closed)return;
            busy=false;
            action.run();
            changed.run();
        });
    }
    private void install(File apk)throws Exception{
        PackageInstaller installer=host.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params=new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(host.getPackageName());
        if(android.os.Build.VERSION.SDK_INT>=31)
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
        int session=installer.createSession(params);
        try(PackageInstaller.Session s=installer.openSession(session)){
            try(InputStream input=new FileInputStream(apk);OutputStream out=s.openWrite("base.apk",0,apk.length())){
                byte[] buf=new byte[32768];
                int n;
                while((n=input.read(buf))!=-1)out.write(buf,0,n);
                s.fsync(out);
            }
            Intent result=new Intent(host,InstallResult.class);
            int flags=PendingIntent.FLAG_UPDATE_CURRENT;
            if(android.os.Build.VERSION.SDK_INT>=31)flags|=PendingIntent.FLAG_MUTABLE;
            s.commit(PendingIntent.getBroadcast(host,session,result,flags).getIntentSender());
        }catch(Exception error){installer.abandonSession(session);throw error;}
    }
    String message(){
        if (failed) return host.localized.getString(R.string.update_failed);
        if (busy) return host.localized.getString(R.string.wait);
        if (release != null) return host.localized.getString(R.string.available, release.version);
        return checked ? host.localized.getString(R.string.up_to_date) : "";
    }
    int label() {
        return file != null ? R.string.install : release != null ? R.string.download : R.string.check;
    }
    void close(){
        closed=true;
        worker.shutdownNow();
        if(file!=null)file.delete();
    }
}
