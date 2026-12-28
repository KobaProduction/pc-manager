package com.kobaproduction.remote;

import android.content.Context;
import android.content.pm.*;
import java.net.*;
import javax.net.ssl.HttpsURLConnection;
import java.io.*;
import java.security.*;
import java.util.Locale;
import org.json.*;

final class UpdateFeed {
    static final class Release {
        final String version,url,digest;
        final long size,code;
        Release(String version,String url,String digest,long size,long code){
            this.version=version;this.url=url;this.digest=digest;this.size=size;this.code=code;
        }
    }
    private static final String API="https://api.github.com/repositories/1407669664/releases?per_page=100";
    private static final String SOURCE="https://github.com/KobaProduction/pc-manager/releases/download/";
    private final Context app;
    private final boolean nightly;
    private final PackageInfo installed;
    UpdateFeed(Context context){
        app=context.getApplicationContext();
        nightly=app.getPackageName().endsWith(".nightly");
        try{
            installed=app.getPackageManager().getPackageInfo(app.getPackageName(),PackageManager.GET_SIGNING_CERTIFICATES);
        }catch(PackageManager.NameNotFoundException e){throw new IllegalStateException(e);}
    }
    String channel(){return nightly?"nightly":"stable";}
    String version(){return (nightly?"Nightly":"Stable")+"  "+installed.versionName;}
    Release check()throws Exception{
        ByteArrayOutputStream data=new ByteArrayOutputStream();
        transfer(API,data,4*1024*1024);
        JSONArray releases=new JSONArray(data.toString("UTF-8"));
        Release newest=null;
        for(int i=0;i<releases.length();i++){
            Release candidate=parse(releases.getJSONObject(i));
            if(candidate!=null && candidate.code>installed.getLongVersionCode() &&
               (newest==null || candidate.code>newest.code))newest=candidate;
        }
        return newest;
    }
    private Release parse(JSONObject item)throws JSONException{
        String tag=item.getString("tag_name");
        String prefix=nightly?"android-nightly-":"android-v";
        if(item.getBoolean("draft") || nightly!=item.getBoolean("prerelease") || !tag.startsWith(prefix))return null;
        String version=tag.substring(prefix.length());
        if(!version.matches("[0-9]{1,4}\\.[0-9]{1,2}\\.[0-9]{1,4}"))return null;
        String[] parts=version.split("\\.");
        long code=Long.parseLong(parts[0])*1000000+Long.parseLong(parts[1])*10000+Long.parseLong(parts[2]);
        String filename="PCManager-"+channel()+"-"+version+".apk";
        JSONArray files=item.getJSONArray("assets");
        for(int i=0;i<files.length();i++){
            JSONObject asset=files.getJSONObject(i);
            String url=asset.getString("browser_download_url");
            if(!filename.equals(asset.getString("name")) || !(SOURCE+tag+"/"+filename).equals(url))continue;
            String digest=asset.optString("digest");
            long size=asset.getLong("size");
            if(size<=0 || size>200_000_000L || !digest.matches("sha256:[a-f0-9]{64}"))throw new JSONException("Invalid APK");
            return new Release(version,url,digest.substring(7),size,code);
        }
        return null;
    }
    File download(Release release)throws Exception{
        File file=File.createTempFile("update-",".apk",app.getCacheDir());
        try{
            try(FileOutputStream out=new FileOutputStream(file)){transfer(release.url,out,release.size);}
            verify(file,release);
            return file;
        }catch(Exception e){file.delete();throw e;}
    }
    void verify(File file,Release release)throws Exception{
        MessageDigest sha=MessageDigest.getInstance("SHA-256");
        try(InputStream input=new FileInputStream(file)){
            byte[] buf=new byte[32768];
            int n;
            while((n=input.read(buf))!=-1)sha.update(buf,0,n);
        }
        StringBuilder hash=new StringBuilder();
        for(byte b:sha.digest())hash.append(String.format(Locale.ROOT,"%02x",b&255));
        if(file.length()!=release.size || !release.digest.contentEquals(hash))throw new SecurityException();
        PackageInfo apk=app.getPackageManager().getPackageArchiveInfo(file.getPath(),PackageManager.GET_SIGNING_CERTIFICATES);
        if(apk==null || !installed.packageName.equals(apk.packageName) ||
           !release.version.equals(apk.versionName) || apk.getLongVersionCode()!=release.code ||
           !signer(installed).equals(signer(apk)))throw new SecurityException();
    }
    private static android.content.pm.Signature signer(PackageInfo info){
        android.content.pm.Signature[] keys=info.signingInfo.getApkContentsSigners();
        if(keys.length!=1)throw new SecurityException();
        return keys[0];
    }
    private static void transfer(String url,OutputStream out,long limit)throws IOException{
        URL target=new URL(url);
        for(int hop=0;hop<4;hop++){
            if(!"https".equals(target.getProtocol()) || target.getUserInfo()!=null ||
               (target.getPort()!=-1 && target.getPort()!=443) ||
               !java.util.Arrays.asList("api.github.com","github.com","release-assets.githubusercontent.com",
                 "objects.githubusercontent.com","github-releases.githubusercontent.com").contains(target.getHost()))
                throw new IOException("Unexpected redirect");
            HttpsURLConnection http=(HttpsURLConnection)target.openConnection();
            http.setInstanceFollowRedirects(false);
            http.setConnectTimeout(8000);
            http.setReadTimeout(15000);
            http.setRequestProperty("User-Agent","Koba-PC-Manager");
            try{
                int status=http.getResponseCode();
                if(status>=300 && status<400){target=new URL(target,http.getHeaderField("Location"));continue;}
                if(status!=200 || http.getContentLengthLong()>limit)throw new IOException("Download failed");
                try(InputStream in=http.getInputStream()){
                    byte[] bytes=new byte[32768];
                    int n;
                    while((n=in.read(bytes))!=-1){
                        limit-=n;
                        if(limit<0 || Thread.currentThread().isInterrupted())throw new IOException("Cancelled");
                        out.write(bytes,0,n);
                    }
                }
                return;
            }finally{http.disconnect();}
        }
        throw new IOException("Redirect limit");
    }
}
