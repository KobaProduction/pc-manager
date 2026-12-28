package com.kobaproduction.remote;

import android.content.*;
import android.content.pm.PackageInstaller;
import android.widget.Toast;

public final class InstallResult extends BroadcastReceiver {
    @Override public void onReceive(Context context,Intent result){
        int status=result.getIntExtra(PackageInstaller.EXTRA_STATUS,PackageInstaller.STATUS_FAILURE);
        if(status==PackageInstaller.STATUS_PENDING_USER_ACTION){
            Intent confirm=result.getParcelableExtra(Intent.EXTRA_INTENT);
            if(confirm!=null)context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        }else if(status!=PackageInstaller.STATUS_SUCCESS){
            SharedPreferences prefs=context.getSharedPreferences("client", Context.MODE_PRIVATE);
            int choice=prefs.getInt("language",0);
            if(choice!=0){
                android.content.res.Configuration config=new android.content.res.Configuration();
                config.setLocale(java.util.Locale.forLanguageTag(choice==1?"ru":"en"));
                context=context.createConfigurationContext(config);
            }
            Toast.makeText(context,R.string.install_failed,Toast.LENGTH_LONG).show();
        }
    }
}
