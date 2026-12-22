buildscript {
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        // Kept the same as in buildSrc/build.gradle.kts: the version named
        // there is the one the build really loads.
        classpath("com.android.tools.build:gradle:8.13.0")
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.5.0")
    }
}

allprojects {
    repositories {
        google()
        mavenCentral()
    }

    // Tauri's Android library and its plugins ask for Jackson 2.15, and from
    // 2.14 on Jackson needs Android 8 (API 26). On Android 7 - Fire OS 6 is
    // one - the viewer closed the moment it opened: the plugin manager builds
    // its JSON mapper first thing, and that asked for a class the system does
    // not have (java.lang.BootstrapMethodError). 2.13 is the last line that
    // runs on minSdk 24 and has every call Tauri makes. Held for all modules,
    // so each is compiled against the version that ships; it goes only when
    // minSdk reaches 26.
    configurations.configureEach {
        resolutionStrategy.eachDependency {
            if (requested.group.startsWith("com.fasterxml.jackson")) {
                useVersion("2.13.5")
                because("Jackson 2.14+ needs Android API 26; minSdk is 24")
            }
        }
    }
}

tasks.register("clean").configure {
    delete("build")
}

