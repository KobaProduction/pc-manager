package com.kobaproduction.remote;

import android.content.Context;
import android.net.nsd.*;
import android.os.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.util.*;

final class Discovery {
    static final String TYPE="_koba-phone._tcp.";
    static final class Computer {
        final String name,ip,auth,id;
        final boolean password;
        boolean nfc(){return auth.startsWith("nfc-");}
        Computer(String label,String address,String mode,String id){this.id=id;name=label;ip=address;auth=mode;password="password".equals(mode);}
    }
    private final NsdManager nsd;
    private final Runnable changed;
    private final Handler ui=new Handler(Looper.getMainLooper());
    private final Map<String,Computer> pcs=new LinkedHashMap<>();
    private final Map<String,NsdServiceInfo> pending=new LinkedHashMap<>();
    private NsdManager.DiscoveryListener listener;
    private NsdServiceInfo resolving;
    private int generation;
    boolean failed;

    Discovery(Context ctx,Runnable changed){
        this.changed=changed;
        nsd=ctx.getSystemService(NsdManager.class);
    }
    Collection<Computer> devices(){return pcs.values();}
    void start(){
        if(listener!=null) return;
        failed=false;
        int session=++generation;
        listener=new NsdManager.DiscoveryListener(){
            public void onDiscoveryStarted(String type){}
            public void onDiscoveryStopped(String type){}
            public void onStopDiscoveryFailed(String type,int code){}
            public void onStartDiscoveryFailed(String type,int code){
                ui.post(()->{if(session==generation) error();});
            }
            public void onServiceFound(NsdServiceInfo info) {
                ui.post(()->{
                    if(session!=generation || pending.size()+pcs.size()>=24) return;
                    pending.put(info.getServiceName(),info);
                    next(session);
                });
            }
            public void onServiceLost(NsdServiceInfo info){
                ui.post(()->{
                    if(session!=generation)return;
                    String key=info.getServiceName();
                    pending.remove(key);
                    if(pcs.remove(key)!=null)changed.run();
                });
            }
        };
        try{ nsd.discoverServices(TYPE,NsdManager.PROTOCOL_DNS_SD,listener); }
        catch(RuntimeException e){error();}
    }
    void stop(){
        if(listener==null)return;
        ++generation;
        try { nsd.stopServiceDiscovery(listener); } catch(RuntimeException ignored){}
        listener=null;
        pcs.clear();
        pending.clear();
        resolving=null;
        changed.run();
    }
    private void error(){failed=true;stop();}
    @SuppressWarnings("deprecation")
    private void next(int session){
        if(pending.isEmpty() || resolving!=null || session!=generation)return;
        final NsdServiceInfo current=pending.values().iterator().next();
        resolving=current;
        Runnable expired=()->finish(session,current,null);
        ui.postDelayed(expired,5000);
        try{
            nsd.resolveService(current,new NsdManager.ResolveListener(){
                public void onResolveFailed(NsdServiceInfo info,int error){done(null);}
                public void onServiceResolved(NsdServiceInfo info){done(parse(info));}
                private void done(Computer pc){
                    ui.removeCallbacks(expired);
                    ui.post(()->finish(session,current,pc));
                }
            });
        }catch(RuntimeException e){ui.removeCallbacks(expired);finish(session,current,null);}
    }
    private void finish(int session,NsdServiceInfo info,Computer pc){
        if(session!=generation || resolving!=info)return;
        resolving=null;
        String key=info.getServiceName();
        if(pending.remove(key,info) && pc!=null){pcs.put(key,pc);changed.run();}
        next(session);
    }
    private static String attr(NsdServiceInfo info,String name){
        byte[] raw=info.getAttributes().get(name);
        return raw==null?"":new String(raw,StandardCharsets.UTF_8);
    }
    @SuppressWarnings("deprecation")
    private static Computer parse(NsdServiceInfo info){
        InetAddress host=info.getHost();
        String auth=attr(info,"auth");
        String id=attr(info,"id");
        boolean trusted="trusted".equals(auth);
        if(!(host instanceof Inet4Address) || !host.isSiteLocalAddress() || info.getPort()!=(trusted?9174:9173)
            || !"2".equals(attr(info,"v"))) return null;
        if(trusted ? !id.matches("[0-9a-f]{64}") :
            !("code".equals(auth)||"password".equals(auth)||auth.matches("nfc-[0-9a-f]{16}"))) return null;
        String label=attr(info,"name").replaceAll("[\\p{C}]","").trim();
        if(label.length()>48)label=label.substring(0,48);
        return new Computer(label.isEmpty()?"PC":label,host.getHostAddress(),auth,id);
    }
}
