float siftRiftHash(vec2 p) {
    vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}
float siftRiftNoise(vec2 p) {
    vec2 i=floor(p), f=fract(p); f=f*f*(3.0-2.0*f);
    return mix(mix(siftRiftHash(i), siftRiftHash(i+vec2(1,0)), f.x),
               mix(siftRiftHash(i+vec2(0,1)), siftRiftHash(i+vec2(1,1)), f.x), f.y);
}
float siftRiftFbm(vec2 p) {
    float n=0.0, a=0.5;
    for(int i=0;i<4;i++) { n+=a*siftRiftNoise(p); p=mat2(1.6,-1.2,1.2,1.6)*p; a*=0.5; }
    return n;
}
vec4 siftRiftColor(sampler2D destinationTexture, vec2 coord, vec4 material, vec3 viewPosition, float gameTime) {
    float t=gameTime*1200.0;
    vec2 p=coord*vec2(7.0,4.0);
    vec2 warp=vec2(siftRiftFbm(p*.6+vec2(t*.13,0)),siftRiftFbm(p*.6+vec2(4,-t*.12)));
    float n=siftRiftFbm(p+warp*2.5+vec2(t*.17,-t*.09));
    vec3 energy=mix(vec3(0.95,0.57,0.80),vec3(1.0,0.87,0.67),smoothstep(.25,.75,n));
    energy=mix(energy,vec3(1.0,.97,.98),smoothstep(.43,.69,siftRiftFbm(p*.55-warp+t*.055))*.82);
    float mode=material.r;
    if(mode>.85) { // Feathered colored bloom, no depth writes and no opaque cages.
        vec3 glow=mix(vec3(.54,.13,.92),vec3(1.0,.22,.37),n);
        glow=mix(glow,vec3(1.0,.67,.22),smoothstep(.52,.8,n));
        return vec4(glow,material.a*.40);
    }
    if(mode>.55) { return vec4(1.0,.98,.90,1.0); } // thin white-hot edge
    if(mode>.25) { // Orange walls are bright and opaque, never lit like copper.
        return vec4(mix(vec3(1.0,.65,.30),vec3(1.0,.87,.62),n),1.0);
    }
    // Image remains opaque; nearby blocks behind the rift cannot leak through it.
    float nearView=1.0-smoothstep(3.0,15.0,length(viewPosition));
    vec2 drift=(warp-.5)*.015;
    vec2 uv=clamp(coord+drift,vec2(.003),vec2(.997));
    vec3 destination=texture(destinationTexture,uv).rgb;
    destination=mix(destination,vec3(1),.17);
    return vec4(mix(energy,destination,nearView*.78),1.0);
}
