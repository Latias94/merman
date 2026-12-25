package io.merman

import java.lang.reflect.Modifier
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MermanOperationControlApiTest {
    @Test
    fun defaultsHaveJavaOverloads() {
        MermanEngine::class.java.getConstructor(String::class.java)
        MermanEngine::class.java.getMethod("execute", String::class.java, String::class.java)
        MermanEngine::class.java.getMethod(
            "executeControlled",
            String::class.java,
            String::class.java,
            MermanOperationControl::class.java,
        )
        MermanEngine::class.java.getMethod(
            "executeControlled",
            String::class.java,
            String::class.java,
            MermanOperationControl::class.java,
            String::class.java,
        )
        Merman::class.java.getMethod("renderSvg", String::class.java)
        Merman::class.java.getMethod(
            "executeControlled",
            String::class.java,
            String::class.java,
            MermanOperationControl::class.java,
        )
        Merman::class.java.getMethod(
            "executeControlled",
            String::class.java,
            String::class.java,
            MermanOperationControl::class.java,
            String::class.java,
        )
        MermanIconPack::class.java.getConstructor(String::class.java)
        MermanEngineServices::class.java.getConstructor(MermanIconPackSet::class.java)
    }

    @Test
    fun drawListJsonHasJavaOverloads() {
        for (owner in listOf(Merman::class.java, MermanEngine::class.java)) {
            assertEquals(String::class.java, owner.getMethod("drawListJson", String::class.java).returnType)
            assertEquals(
                String::class.java,
                owner.getMethod("drawListJson", String::class.java, String::class.java).returnType,
            )
            assertEquals(
                ByteArray::class.java,
                owner.getMethod("drawListBinary", String::class.java).returnType,
            )
            assertEquals(
                ByteArray::class.java,
                owner.getMethod("drawListBinary", String::class.java, String::class.java).returnType,
            )
            assertEquals(
                MermanOperationResult::class.java,
                owner.getMethod("drawListBinaryResult", String::class.java).returnType,
            )
            assertEquals(
                MermanOperationResult::class.java,
                owner.getMethod("drawListBinaryResult", String::class.java, String::class.java).returnType,
            )
        }
    }

    @Test
    fun executeJavaOverloadsStayUnambiguousForNullOptions() {
        for (owner in listOf(Merman::class.java, MermanEngine::class.java)) {
            val signatures = owner.declaredMethods
                .filter { it.name == "execute" && Modifier.isPublic(it.modifiers) }
                .map { it.parameterTypes.toList() }
                .toSet()

            assertTrue(
                listOf(
                    String::class.java,
                    String::class.java,
                    MermanOperationControl::class.java,
                ) !in signatures,
            )
            assertTrue(
                listOf(
                    String::class.java,
                    String::class.java,
                    MermanOperationControl::class.java,
                    String::class.java,
                ) !in signatures,
            )
        }
    }

    @Test
    fun operationControlIsPubliclyCloseableAndThreadShareable() {
        val controlClass = MermanOperationControl::class.java
        val publicMethods = controlClass.methods.map { it.name }.toSet()
        val publicConstructors = controlClass.constructors.map { it.parameterTypes.toList() }

        assertTrue(AutoCloseable::class.java.isAssignableFrom(controlClass))
        assertTrue(emptyList<Class<*>>() in publicConstructors)
        assertTrue(listOf(Long::class.javaObjectType) in publicConstructors)
        assertTrue(publicMethods.containsAll(setOf("cancel", "isCancelled", "release", "close")))
        assertEquals(2, Merman.TRANSPORT_API_VERSION)
    }

    @Test
    fun statelessExecuteKeepsTheLegacySignatureAndAddsControlledDispatch() {
        val signatures = Merman::class.java.declaredMethods
            .filter { it.name == "execute" && Modifier.isPublic(it.modifiers) }
            .map { it.parameterTypes.toList() }
            .toSet()

        assertTrue(
            listOf(
                String::class.java,
                String::class.java,
                String::class.java,
                String::class.java,
            ) in signatures,
        )
        assertTrue(
            listOf(
                String::class.java,
                String::class.java,
                MermanOperationControl::class.java,
                String::class.java,
                String::class.java,
            ) in signatures,
        )
    }

    @Test
    fun reusableExecuteKeepsTheLegacySignatureAndAddsControlledDispatch() {
        val signatures = MermanEngine::class.java.declaredMethods
            .filter { it.name == "execute" && Modifier.isPublic(it.modifiers) }
            .map { it.parameterTypes.toList() }
            .toSet()

        assertTrue(
            listOf(
                String::class.java,
                String::class.java,
                String::class.java,
                String::class.java,
            ) in signatures,
        )
        assertTrue(
            listOf(
                String::class.java,
                String::class.java,
                MermanOperationControl::class.java,
                String::class.java,
                String::class.java,
            ) in signatures,
        )
    }
}
